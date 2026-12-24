The certificates of the download's tests (`../fetch.rs`), for a server on
127.0.0.1: `ca.pem`, an authority made for them, `leaf.pem`, the server's
certificate by it, and `key.pem`, the server's key. The authority's own
key is not kept. Nothing but the tests trusts it, and the key guards
nothing. They are valid until 2126.
