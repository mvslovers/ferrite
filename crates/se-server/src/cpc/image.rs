//! The image's orders (D229 step 3b): the CPU orders and the rate control,
//! as `ferrite run`'s commands give them (D224), carried out by the CPC
//! process over the control connection.
//!
//! An order goes only to a CPC that serves (`not-operating`,
//! `operating`), else it is 409 `wrong-state`, its outcome known. Each CPU
//! acts at its next interruption point: the CPC answers within its bound
//! of 2 s, naming the CPUs that have not acted yet, and the SE shows them
//! `pending` until the CPC says that their part is done (`Late`). When
//! the connection ends while the order is out, the outcome is not known:
//! 502 `outcome-unknown` (FE0711E, D240 Q4).
//!
//! The rate control is a console setting (openapi.yaml's conventions):
//! the SE keeps its positions across a power-on reset and gives them to
//! the new CPC process, as the switches of the 155 and 168 keep theirs.

use std::collections::BTreeMap;
use std::sync::Arc;

use ferrite_control::{self as control, Order, OrderKind, Refused, ReplyKind};
use ferrite_se_api::{
    self as api, CpcStateName, CpuAddress, CpuStateName, Image, Problem, ProblemType,
};

use super::{Link, State, message};
use crate::{Se, problem};

/// An order to the image's CPUs, as an operation of the API gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuOrder {
    /// `start`: a CPU; without one, those the operator stopped.
    Start,
    /// `stop`: a CPU; without one, every CPU.
    Stop,
    /// `restart`: PSW restart, CPU 0 without an address.
    Restart,
    /// `interrupt`: the interrupt key, CPU 0 without an address.
    Interrupt,
    /// `checkstop`: a machine malfunction, CPU 0 without an address.
    CheckStop,
    /// `storeStatus`: a stopped CPU's status, CPU 0 without an address.
    StoreStatus,
    /// `reset`: system reset, normal or clear.
    Reset {
        /// The clear reset.
        clear: bool,
    },
    /// `setRate`: the rate control of a CPU, or of each.
    Rate(control::Rate),
}

/// The rate control's positions the SE keeps: every CPU's, and those set
/// for one CPU since.
#[derive(Clone, Debug, Default)]
pub(crate) struct Rates {
    all: Option<control::Rate>,
    one: BTreeMap<u16, control::Rate>,
}

impl Rates {
    /// The position `rate` of the CPU `cpu`, or of each.
    pub(crate) fn set(&mut self, cpu: Option<u16>, rate: control::Rate) {
        match cpu {
            None => {
                self.all = Some(rate);
                self.one.clear();
            }
            Some(c) => {
                self.one.insert(c, rate);
            }
        }
    }

    /// The orders that give a new CPC process of `cpus` CPUs these
    /// positions; none for the process position, where it starts.
    pub(crate) fn orders(&self, cpus: u16) -> Vec<OrderKind> {
        let all = self.all.unwrap_or(control::Rate::Process);
        let mut orders = Vec::new();
        if all != control::Rate::Process {
            orders.push(OrderKind::Rate {
                cpu: None,
                rate: all,
            });
        }
        orders.extend(
            self.one
                .iter()
                .filter(|&(&c, &r)| c < cpus && r != all)
                .map(|(&c, &r)| OrderKind::Rate {
                    cpu: Some(c),
                    rate: r,
                }),
        );
        orders
    }
}

/// The parts of orders given to CPUs and not yet done, by order and CPU;
/// and those the CPC said are done before the SE took the reply that
/// named them (the reply and the event come on two threads).
#[derive(Clone, Debug, Default)]
pub(crate) struct Pending {
    out: Vec<(u64, u16)>,
    early: Vec<(u64, u16)>,
}

impl Pending {
    /// The CPUs of the order `id` that had not done their part when the
    /// CPC replied.
    pub(crate) fn given(&mut self, id: u64, cpus: &[u16]) {
        for &cpu in cpus {
            if let Some(i) = self.early.iter().position(|&p| p == (id, cpu)) {
                self.early.swap_remove(i);
            } else {
                self.out.push((id, cpu));
            }
        }
    }

    /// The CPU `cpu` has done its part of the order `id` (`Late`).
    pub(crate) fn done(&mut self, id: u64, cpu: u16) {
        if let Some(i) = self.out.iter().position(|&p| p == (id, cpu)) {
            self.out.swap_remove(i);
        } else {
            self.early.push((id, cpu));
        }
    }

    /// Whether a part of an order waits for the CPU `cpu`.
    fn waits(&self, cpu: u16) -> bool {
        self.out.iter().any(|&(_, c)| c == cpu)
    }
}

impl State {
    /// Marks the CPUs whose part of an order is not done yet.
    pub(crate) fn mark_pending(&mut self) {
        for c in &mut self.cpus {
            c.pending = Some(self.pending.waits(u16::from(c.address.0)));
        }
    }
}

/// A refusal of the CPC as a problem: 502 `outcome-unknown` when the
/// connection ended while the order was out (FE0711E), else 409
/// `wrong-state` with the CPC's words.
pub(crate) fn refusal(r: &Refused) -> Problem {
    let unknown = format!("FE{:04}E", control::number::OUTCOME_UNKNOWN);
    match r.text.strip_prefix(&unknown) {
        Some(text) => Problem {
            message_id: Some(unknown),
            ..problem(ProblemType::OutcomeUnknown, 502, text.trim_start())
        },
        None => problem(ProblemType::WrongState, 409, r.text.clone()),
    }
}

/// A CPU named by a request's body that the image does not have.
pub(super) fn no_cpu(cpu: CpuAddress, cpus: usize) -> Problem {
    Problem::invalid(vec![api::FieldError::member(
        &api::Pointer::root().child("cpu"),
        format!(
            "the image has no CPU {:X} (0 to {:X})",
            cpu.0,
            cpus.saturating_sub(1)
        ),
    )])
}

impl Se {
    /// The CPC that serves, for an order: 409 `wrong-state` where none
    /// serves, or where its connection is lost, so that the order is not
    /// sent and its outcome is known.
    pub(crate) fn serving(&self, s: &State) -> Result<Arc<dyn Link>, Problem> {
        match (&s.held, &s.name) {
            (Some(h), CpcStateName::NotOperating | CpcStateName::Operating) if !h.cpc.lost() => {
                Ok(Arc::clone(&h.cpc))
            }
            (_, name) => Err(problem(
                ProblemType::WrongState,
                409,
                format!("no CPC process serves the CPC ({})", name.name()),
            )),
        }
    }

    /// Gives `kind` to the CPC `cpc` as the order numbered `id`.
    pub(crate) fn give(
        &self,
        cpc: &dyn Link,
        id: u64,
        kind: OrderKind,
    ) -> Result<ReplyKind, Problem> {
        cpc.order(Order::new(id, kind))
            .map(|r| r.kind)
            .map_err(|r| refusal(&r))
    }

    /// An order to the image's CPUs (`start`, `stop`, `restart`,
    /// `interrupt`, `checkstop`, `storeStatus`, `reset`, `setRate`):
    /// `disruptive` as the operation is for this request (D240 Q1), which
    /// the SE refuses while a disruptive job runs (Q3). The image as it is
    /// after the CPC's reply.
    pub fn cpu_order(
        &self,
        order: CpuOrder,
        cpu: Option<CpuAddress>,
        disruptive: bool,
    ) -> Result<Image, Problem> {
        self.refresh();
        let starts = matches!(order, CpuOrder::Start | CpuOrder::Restart);
        let (cpc, kind) = {
            let mut s = self.state();
            if disruptive && let Some(busy) = &s.busy_job {
                return Err(self.busy(busy));
            }
            let cpc = self.serving(&s)?;
            let named = match cpu {
                Some(c) if usize::from(c.0) >= s.cpus.len() => {
                    return Err(no_cpu(c, s.cpus.len()));
                }
                c => c.map(|c| u16::from(c.0)),
            };
            let one = named.unwrap_or(0);
            let kind = match order {
                CpuOrder::Start => OrderKind::Start { cpu: named },
                CpuOrder::Stop => OrderKind::Stop { cpu: named },
                CpuOrder::Restart => OrderKind::Restart { cpu: one },
                CpuOrder::Interrupt => OrderKind::Interrupt { cpu: one },
                CpuOrder::CheckStop => OrderKind::CheckStop { cpu: one },
                CpuOrder::StoreStatus => {
                    let stopped = s
                        .cpus
                        .get(usize::from(one))
                        .is_some_and(|c| c.state == CpuStateName::Stopped);
                    if !stopped {
                        return Err(problem(
                            ProblemType::NotStopped,
                            409,
                            format!(
                                "CPU {one:X} is not stopped: store status needs the stopped state"
                            ),
                        ));
                    }
                    OrderKind::StoreStatus { cpu: one }
                }
                CpuOrder::Reset { clear } => OrderKind::Reset { clear },
                CpuOrder::Rate(rate) => OrderKind::Rate { cpu: named, rate },
            };
            // So that the load of an activation that waits does not come in
            // between, over what the start begins.
            s.starts_out += u32::from(starts);
            (cpc, kind)
        };
        let id = self.next_order();
        let reply = self.give(&*cpc, id, kind.clone());
        if starts {
            // One that the CPC refuses leaves the load waiting.
            let mut s = self.state();
            s.starts_out -= 1;
            s.wait_overtaken |= reply.is_ok() && s.waiting.is_some();
        }
        let reply = reply?;
        let (messages, pending) = match reply {
            ReplyKind::Done { messages, pending } => (messages, pending),
            other => {
                return Err(crate::failed(format!(
                    "the CPC replied to the order with {other:?}"
                )));
            }
        };
        if let OrderKind::Rate { cpu, rate } = kind {
            self.state().rates.set(cpu, rate);
        }
        {
            let mut s = self.state();
            s.pending.given(id, &pending);
            s.mark_pending();
        }
        for m in &messages {
            self.say(message(m));
        }
        self.refresh();
        let s = self.state();
        self.publish_status(&s);
        Ok(self.image_in_use(&s))
    }

    /// Gives the CPC process the SE started the console settings the SE
    /// keeps: the rate control's positions, then the compares.
    pub(crate) fn give_settings(&self, cpc: &dyn Link, cpus: u16) {
        let orders = self.state().rates.orders(cpus);
        for kind in orders {
            let id = self.next_order();
            if let Err(p) = self.give(cpc, id, kind) {
                self.setting_lost(&p.detail.unwrap_or_default());
            }
        }
        self.give_compares(cpc);
    }

    /// Says that the new CPC process did not take a setting (FE0809W), a
    /// hardware message (D244 Q2).
    pub(crate) fn setting_lost(&self, why: &str) {
        self.say_hardware(api::Message {
            id: format!("FE{:04}W", crate::number::SETTING_LOST),
            severity: api::Severity::Warning,
            text: format!("the CPC process did not take a setting the SE keeps: {why}"),
            time: Some(crate::now()),
            cpu: None,
            device: None,
            acting_user: None,
            request_id: None,
            line: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rates_kept_are_given_as_set() {
        let mut r = Rates::default();
        assert!(r.orders(2).is_empty());
        r.set(Some(1), control::Rate::Step);
        assert_eq!(
            r.orders(2),
            vec![OrderKind::Rate {
                cpu: Some(1),
                rate: control::Rate::Step
            }]
        );
        // A CPU the new process does not have takes none.
        assert!(r.orders(1).is_empty());
        r.set(None, control::Rate::Step);
        r.set(Some(0), control::Rate::Process);
        assert_eq!(
            r.orders(2),
            vec![
                OrderKind::Rate {
                    cpu: None,
                    rate: control::Rate::Step
                },
                OrderKind::Rate {
                    cpu: Some(0),
                    rate: control::Rate::Process
                },
            ]
        );
        r.set(None, control::Rate::Process);
        assert!(r.orders(2).is_empty());
    }

    #[test]
    fn a_part_done_before_its_reply_is_taken_is_not_pending() {
        let mut p = Pending::default();
        p.given(7, &[0, 1]);
        assert!(p.waits(0) && p.waits(1));
        p.done(7, 0);
        assert!(!p.waits(0) && p.waits(1));
        // The CPC says CPU 2's part of order 8 is done before the SE has
        // taken the reply that names it.
        p.done(8, 2);
        p.given(8, &[2]);
        assert!(!p.waits(2));
        p.done(7, 1);
        assert!(!p.waits(1));
        assert!(p.out.is_empty() && p.early.is_empty());
    }

    #[test]
    fn a_refusal_whose_outcome_is_unknown_is_502() {
        let unknown = refusal(&Refused {
            id: 3,
            text: control::Message::error(
                control::number::OUTCOME_UNKNOWN,
                "the connection to the CPC ended; whether the order was carried out is not known",
            )
            .to_string(),
        });
        assert_eq!(unknown.status, Some(502));
        assert_eq!(unknown.message_id.as_deref(), Some("FE0711E"));
        assert_eq!(
            unknown.detail.as_deref(),
            Some("the connection to the CPC ended; whether the order was carried out is not known")
        );
        let refused = refusal(&Refused {
            id: 4,
            text: "CPU 1 is not stopped".into(),
        });
        assert_eq!(refused.status, Some(409));
        assert_eq!(refused.detail.as_deref(), Some("CPU 1 is not stopped"));
    }
}
