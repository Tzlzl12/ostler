pub use ostler::behavior_policy;

pub fn config_probe(policy: ostler::BehaviorPolicy) -> &'static str {
    let missing = std::path::PathBuf::from("reexport-missing-runtime.toml");
    match ostler::Kernel::builder()
        .policy(policy)
        .config_file(&missing)
        .prepare()
    {
        Err(ostler::ManagementError::Io { path, source }) => {
            assert_eq!(path, std::path::absolute(&missing).expect("absolute"));
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
            assert!(!missing.exists());
            "reexport-io"
        }
        other => panic!("re-exported config grant must reach Io, not a policy denial: {other:?}"),
    }
}
