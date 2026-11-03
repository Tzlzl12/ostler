fn main() {
    let policy = policy_reexport::behavior_policy!("policy.toml");
    println!("{}", policy_reexport::config_probe(policy));
}
