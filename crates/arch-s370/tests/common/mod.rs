//! Parts shared by the tests that run against the oracle.

use ferrite_arch_s370::Cpu;
use ferrite_oracle::{Arch, CpuState};

/// Main storage size; must match `tools/oracle/oracle.cnf`.
pub const MAIN_SIZE: u64 = 1024 * 1024;

/// The CPU identification of the oracle (`tools/oracle/oracle.cnf`).
pub const ORACLE_CPU_ID: u64 = 0xFD00_0001_0586_0000;

/// The oracle's view of a Ferrite CPU.
pub fn oracle_state(cpu: &Cpu) -> CpuState {
    let mut s = CpuState::new(Arch::S370);
    s.cpu_address = cpu.cpu_address;
    s.psw[..8].copy_from_slice(&cpu.psw.to_bytes());
    for i in 0..16 {
        s.gpr[i] = u64::from(cpu.gpr[i]);
        s.cr[i] = u64::from(cpu.cr[i]);
    }
    for (i, f) in cpu.fpr.iter().enumerate() {
        s.fpr[2 * i] = *f;
    }
    s.prefix = u64::from(cpu.prefix);
    s.cpu_timer = cpu.cpu_timer;
    s.clock_comparator = cpu.clock_comparator;
    s
}
