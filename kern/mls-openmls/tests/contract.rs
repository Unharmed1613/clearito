use clearito_mls_openmls::OpenMlsEngine;

mod suite_0020 {
    clearito_mls_api::contract_tests!(super::OpenMlsEngine::new_0020());
}

mod suite_0011 {
    clearito_mls_api::contract_tests!(super::OpenMlsEngine::new_0011());
}

#[test]
fn replay_is_reported_as_already_used() {
    use clearito_mls_api::{MlsError, contract};
    let (mut a, mut b) = contract::pair(&|| Box::new(OpenMlsEngine::new_0011()));
    let m = a.encrypt("once");
    b.decrypt(&m).unwrap();
    assert_eq!(b.decrypt(&m), Err(MlsError::AlreadyUsed));
}
