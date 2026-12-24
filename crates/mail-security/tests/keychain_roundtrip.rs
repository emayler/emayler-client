//! Real-keychain round-trip. Ignored by default because it touches the
//! developer's actual OS keychain; run explicitly with:
//!   cargo test -p mail-security --test keychain_roundtrip -- --ignored

use mail_security::{KeychainStore, Secret, SecretStore};

#[test]
#[ignore = "hits the real OS keychain; run with --ignored"]
fn keychain_round_trips_secret() {
    let account = format!("emayl-integration-test-{}", std::process::id());
    let store = KeychainStore::new();

    let secret = Secret::Password("integration-test-only-password".to_string());
    store.put(&account, &secret).expect("keychain put");
    assert_eq!(store.get(&account).expect("keychain get"), Some(secret));

    let oauth = Secret::OAuthRefresh {
        provider: "integration-test".to_string(),
        token: "integration-test-only-token".to_string(),
    };
    store.put(&account, &oauth).expect("keychain put oauth");
    assert_eq!(
        store.get(&account).expect("keychain get oauth"),
        Some(oauth)
    );

    store.delete(&account).expect("keychain delete");
    assert_eq!(
        store.get(&account).expect("keychain get after delete"),
        None
    );
}
