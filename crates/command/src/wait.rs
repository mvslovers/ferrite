//! The load during activation that waits for a client (`load_waits_for`
//! of the reset profile): what `ferrite run` and the Support Element say
//! of it, and whether the device they wait for has its client. At a real
//! machine the operator switches the console's display on before the load.
//!
//! The messages of a wait name the device and its LU name, as another
//! display may have the next client that asks for none.

use std::time::Duration;

use ferrite_control::DeviceState;

use crate::message::{Message, number};

/// How often the device is looked at while a load waits for its client.
pub const LOOK: Duration = Duration::from_millis(100);

/// Whether the client is there for which a load waits at `device`; an
/// error where none can come: a device not attached, or one that no client
/// connects to.
pub fn arrived(device: &DeviceState) -> Result<bool, String> {
    let n = device.number;
    if !device.attached {
        let why = device.not_attached.as_deref().unwrap_or("not attached");
        return Err(format!(
            "the load waits for device {n:03X}, which the power-on reset did not attach: {why}"
        ));
    }
    if device.lu.is_none() {
        return Err(format!(
            "the load waits for device {n:03X}, a {}: neither a TN3270 display nor a telnet \
             console",
            device.device_type
        ));
    }
    Ok(device.ready == Some(true))
}

/// The load by `profile` waits for a client on `device` (FE0241I): the
/// TN3270 server listens on `at`, and `ways` says what ends the wait.
pub fn waits(device: &DeviceState, profile: &str, at: Option<&str>, ways: &str) -> Message {
    let lu = device.lu.as_deref().unwrap_or_default();
    let at = at.map_or_else(String::new, |at| format!(" on {at}"));
    Message::info(
        number::LOAD_WAITS,
        format!(
            "the load by profile {profile} waits for a client on {:03X}: connect one{at} with \
             the LU name {lu}; {ways}",
            device.number
        ),
    )
}

/// The wait for a client on `device` has ended (FE0242I): `why`, and what
/// follows.
pub fn ended(device: u16, why: &str) -> Message {
    Message::info(
        number::LOAD_WAIT_ENDED,
        format!("the load no longer waits for a client on {device:03X}: {why}"),
    )
}

/// The load cannot wait for its device (FE0243E): `why`, of [`arrived`].
pub fn cannot(why: &str) -> Message {
    Message::error(
        number::LOAD_CANNOT_WAIT,
        format!("{why}; the CPC is reset, not loaded"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(device_type: &str, lu: Option<&str>, ready: bool) -> DeviceState {
        DeviceState {
            number: 0x010,
            device_type: device_type.into(),
            model: None,
            control_units: Vec::new(),
            paths: Vec::new(),
            attached: true,
            not_attached: None,
            backend: None,
            ready: Some(ready),
            lu: lu.map(str::to_owned),
            session: None,
            medium: None,
            starts: None,
            channel_set: None,
        }
    }

    #[test]
    fn a_client_is_there_or_none_can_come() {
        assert_eq!(arrived(&device("3278", Some("010"), false)), Ok(false));
        assert_eq!(arrived(&device("3278", Some("010"), true)), Ok(true));
        assert_eq!(arrived(&device("3215", Some("CONS"), true)), Ok(true));
        // The integrated console and a disk have no LU name.
        assert!(arrived(&device("3215", None, true)).is_err());
        assert!(arrived(&device("3350", None, true)).is_err());
        let mut d = device("3278", Some("010"), true);
        d.attached = false;
        d.not_attached = Some("no path".into());
        assert!(arrived(&d).unwrap_err().ends_with("attach: no path"));
    }

    #[test]
    fn a_wait_says_where_to_connect_and_what_ends_it() {
        let d = device("3278", Some("CONS"), false);
        assert_eq!(
            waits(&d, "mvs", Some("127.0.0.1:3270"), "`load` loads at once").to_string(),
            "FE0241I the load by profile mvs waits for a client on 010: connect one on \
             127.0.0.1:3270 with the LU name CONS; `load` loads at once"
        );
    }
}
