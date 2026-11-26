fn main() {
    let policy = host::behavior_policy!("policy.toml",);
    let expected = host::BehaviorPolicy::default().allow_package_directory("granted-dir");
    assert_eq!(format!("{policy:?}"), format!("{expected:?}"));

    let missing = std::path::Path::new("renamed-missing-runtime.toml");
    match host::Kernel::builder()
        .policy(host::behavior_policy!("policy.toml"))
        .config_file(missing)
        .prepare()
    {
        Err(host::ManagementError::Kernel(host::Error::BehaviorDenied { behavior, target })) => {
            assert_eq!(behavior, "configuration file reading");
            assert!(target.is_none());
            assert!(!missing.exists());
        }
        other => panic!("closed config read must be BehaviorDenied, not Io: {other:?}"),
    }

    let mut kernel =
        host::Kernel::with_policy(host::Limits::default(), policy).expect("renamed policy");
    match kernel.register("other-dir") {
        Err(host::ManagementError::Kernel(host::Error::BehaviorDenied { behavior, .. })) => {
            assert_eq!(behavior, "package directory loading");
        }
        other => panic!("ungranted directory must be denied before Io: {other:?}"),
    }
    match kernel.register("granted-dir") {
        Err(host::ManagementError::Io { source, .. }) => {
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("exact compiled directory grant must reach Io: {other:?}"),
    }
    assert!(!std::path::Path::new("other-dir").exists());
    assert!(!std::path::Path::new("granted-dir").exists());
    println!("renamed-ok");
}
