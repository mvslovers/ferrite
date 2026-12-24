//! FE0504W, when a TN3270 client smaller than the IOCP's model of its
//! display connects, or a dynamic one whose size the display cannot take
//! (D167 Q5).

use ferrite::client_size;
use ferrite_devices::ds3270::Model;
use ferrite_host::server::Client;

#[test]
fn the_operator_is_told_of_a_smaller_or_unusable_client() {
    assert_eq!(
        client_size(0x010, Client::Model(2), Model::M4).to_string(),
        "FE0504W 010: the client is 24x80 (a 3278 model 2), the IOCP's model 4 43x80: the \
         display takes the client's size; a program that writes 43x80 screens gets operation \
         check"
    );
    assert_eq!(
        client_size(0x0C0, Client::Dynamic(Some((40, 100))), Model::M4).to_string(),
        "FE0504W 0C0: the client is 40x100 (IBM-DYNAMIC), the IOCP's model 4 43x80: the \
         display takes the client's size; a program that writes 43x80 screens gets operation \
         check"
    );
    assert_eq!(
        client_size(0x0C1, Client::Dynamic(None), Model::M2).to_string(),
        "FE0504W 0C1: the client IBM-DYNAMIC gave no size within 5 seconds: the display takes \
         the IOCP's model 2, 24x80"
    );
    assert_eq!(
        client_size(0x0C2, Client::Dynamic(Some((200, 100))), Model::M4).to_string(),
        "FE0504W 0C2: the client IBM-DYNAMIC is 200x100, more than 16384 positions: the \
         display takes the IOCP's model 4, 43x80"
    );
    assert!(
        client_size(0x0C3, Client::Dynamic(Some((20, 80))), Model::M2)
            .to_string()
            .contains("is 20x80, fewer than 24x80:")
    );
}
