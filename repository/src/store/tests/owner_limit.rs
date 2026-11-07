//! bug-948: the server holds owner names to the same 100-byte `OWNER_LIMIT`
//! the client does: registration and the login challenge refuse a longer one
//! with the ordinary invalid-owner error.

use super::*;

const TOO_LONG: &str = "invalid owner name: owner name is too long";

#[test]
fn registration_accepts_a_100_byte_owner_and_refuses_101() {
    let (_temp, store) = test_store();
    let longest = format!("L{}", "a".repeat(99));
    assert_eq!(longest.len(), 100);
    register_keys(&store, &longest);
    assert_eq!(store.count_owners().unwrap(), 1);

    let too_long = format!("{longest}a");
    let (auth, auth_proof, ident, ident_proof) = registration_payload(&too_long);
    let err = store
        .register_owner(&too_long, &auth, &auth_proof, &ident, &ident_proof)
        .unwrap_err();
    assert_eq!(err, TOO_LONG);
    assert_eq!(store.count_owners().unwrap(), 1);
}

#[test]
fn the_login_challenge_refuses_an_owner_over_100_bytes() {
    let (_temp, store) = test_store();
    let longest = format!("L{}", "a".repeat(99));
    register_keys(&store, &longest);
    store
        .create_challenge(&longest)
        .expect("a 100-byte owner is challenged");
    let err = store.create_challenge(&format!("{longest}a")).unwrap_err();
    assert_eq!(err, TOO_LONG);
}
