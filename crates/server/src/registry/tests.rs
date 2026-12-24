use super::*;
use crate::config_api::ProviderInput;

#[test]
fn a_missing_base_url_never_sends_a_vendor_key_to_another_host() {
    let record = |vendor: Vendor, kind| {
        ProviderInput {
            name: Some("p".into()),
            kind: Some(kind),
            vendor: Some(vendor.as_str().into()),
            api_key: Some("k".into()),
            ..Default::default()
        }
        .create()
        .unwrap()
    };
    for vendor in [Vendor::Azure, Vendor::Minimax, Vendor::CloudflareWorkersAi] {
        let rec = record(vendor, ProviderKind::Openai);
        assert!(Registry::check_provider(&rec, "m").is_err(), "{vendor:?}");
    }
    let zai = record(Vendor::Zai, ProviderKind::Openai);
    assert_eq!(
        vendor_base_url(&zai).unwrap(),
        Some("https://api.z.ai/api/v1")
    );
    let xai = record(Vendor::Xai, ProviderKind::Openai);
    assert_eq!(vendor_base_url(&xai).unwrap(), Some("https://api.x.ai/v1"));
    let openai = record(Vendor::Openai, ProviderKind::Openai);
    assert_eq!(vendor_base_url(&openai).unwrap(), None);
}
