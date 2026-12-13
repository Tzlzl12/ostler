//! Static admission and ownership. Generated core functions trap if invoked.
//! This suite only prepares components. Guest execution needs real SDK fixtures.

use ostler::{CompilationLimits, CompileError, Component, Engine, EngineConfig};
use ostler_build::{BuildError, BuildOptions, componentize};
use sha2::{Digest, Sha256};
use std::sync::Barrier;
use wasm_encoder::{ComponentSection, CustomSection, ModuleSection, NestedComponentSection};
use wit_component::{ComponentEncoder, StringEncoding, dummy_module, embed_component_metadata};
use wit_parser::{ManglingAndAbi, Resolve};

const WIT: &str = include_str!("../../../wit/astra/plugin.wit");
const FINAL: &str = "ostler.contract";
const BUILD: &str = "ostler.contract.build";
const EMPTY: &[u8] = br#"{"schema":1,"exports":[],"imports":[]}"#;

fn section<'a>(name: &'a str, data: &'a [u8]) -> CustomSection<'a> {
    CustomSection {
        name: name.into(),
        data: data.into(),
    }
}

fn append(bytes: &mut Vec<u8>, name: &str, data: &[u8]) {
    ComponentSection::append_to_component(&section(name, data), bytes);
}

fn module(source: &str) -> Vec<u8> {
    let mut resolve = Resolve::default();
    let package = resolve.push_str("plugin.wit", source).unwrap();
    let world = resolve.select_world(&[package], Some("plugin")).unwrap();
    let mut core = dummy_module(&resolve, world, ManglingAndAbi::Standard32);
    embed_component_metadata(&mut core, &resolve, world, StringEncoding::UTF8, false).unwrap();
    core
}

fn binary(source: &str) -> Vec<u8> {
    let mut bytes = ComponentEncoder::default()
        .module(&module(source))
        .unwrap()
        .validate(true)
        .encode()
        .unwrap();
    append(&mut bytes, FINAL, EMPTY);
    bytes
}

fn engine(limits: CompilationLimits) -> Engine {
    Engine::with_config(EngineConfig {
        compilation: limits,
        ..Default::default()
    })
    .unwrap()
}

fn reject(engine: &Engine, input: &[u8]) {
    assert!(engine.inspect(input).is_err());
    assert!(engine.compile(input).is_err());
}

// KA-T25–28, EA-T11/12/14/15, SD-T37
#[test]
fn only_one_outer_declaration_is_authoritative() {
    let engine = Engine::new().unwrap();
    let mut core = wasm_encoder::Module::new();
    core.section(&section(FINAL, b"invalid"));
    let mut nested = wasm_encoder::Component::new();
    nested.section(&section(FINAL, EMPTY));
    let mut outer = wasm_encoder::Component::new();
    outer.section(&ModuleSection(&core));
    outer.section(&NestedComponentSection(&nested));
    outer.section(&section(BUILD, EMPTY));
    outer.section(&section("notes", b"ostler.contract"));
    let mut bytes = outer.finish();
    reject(&engine, &bytes);
    let mut valid_core = wasm_encoder::Module::new();
    valid_core.section(&section(FINAL, EMPTY));
    reject(&engine, &valid_core.finish());
    reject(&engine, b"(component)");
    for bad in [
        b"".as_slice(),
        b"\xff",
        br#"{"schema":2,"imports":[],"exports":[]}"#,
    ] {
        let mut malformed = bytes.clone();
        append(&mut malformed, FINAL, bad);
        reject(&engine, &malformed);
    }
    append(&mut bytes, FINAL, EMPTY);
    let info = engine.inspect(&bytes).unwrap();
    assert!(info.descriptor().metadata().is_none());
    assert!(engine.compile(&bytes).is_err(), "missing required ABI");
    append(&mut bytes, FINAL, EMPTY);
    reject(&engine, &bytes);
    bytes.truncate(bytes.len() - 1);
    reject(&engine, &bytes);
}

// KA-T29/38/39, EA-T01/02/04/13/17, SD-T35/36/40–43
#[test]
fn componentization_uses_the_unique_core_marker_and_hashes_every_byte() {
    let options = BuildOptions::default();
    let mut core = module(WIT);
    assert!(componentize(&core, &options).is_err());
    let mut invalid = core.clone();
    append(&mut invalid, BUILD, b"null");
    assert!(componentize(&invalid, &options).is_err());
    append(&mut core, BUILD, EMPTY);
    let mut bytes = componentize(&core, &options).unwrap();
    wasmparser::Validator::new().validate_all(&bytes).unwrap();
    let exact = BuildOptions {
        max_input_bytes: core.len(),
        max_output_bytes: bytes.len(),
        ..BuildOptions::default()
    };
    assert_eq!(componentize(&core, &exact).unwrap(), bytes);
    assert!(matches!(
        componentize(
            &core,
            &BuildOptions {
                max_input_bytes: core.len() - 1,
                ..exact.clone()
            }
        ),
        Err(BuildError::InputLimit)
    ));
    assert!(matches!(
        componentize(
            &core,
            &BuildOptions {
                max_output_bytes: bytes.len() - 1,
                ..exact
            }
        ),
        Err(BuildError::OutputLimit)
    ));
    assert!(componentize(&bytes, &options).is_err());
    append(&mut core, BUILD, EMPTY);
    assert!(componentize(&core, &options).is_err());

    let engine = Engine::new().unwrap();
    let before = engine.inspect(&bytes).unwrap();
    assert_eq!(before.source_size(), bytes.len());
    assert_eq!(before.digest().as_slice(), &Sha256::digest(&bytes)[..]);
    assert!(before.descriptor().metadata().is_none());
    let prepared = engine.compile(&bytes).unwrap();
    assert_eq!(prepared.info(), &before);
    assert!(engine.clone().owns(&prepared));
    assert!(
        !Engine::with_config(EngineConfig::default())
            .unwrap()
            .owns(&prepared)
    );
    append(&mut bytes, "unrelated", b"change");
    let after = engine.inspect(&bytes).unwrap();
    assert_ne!(before.digest(), after.digest());
    assert_eq!(before.descriptor(), after.descriptor());
    assert_eq!(after.digest().as_slice(), &Sha256::digest(&bytes)[..]);
    append(&mut bytes, FINAL, EMPTY);
    reject(&engine, &bytes);
}

// KA-T40–43, EA-T14/17/18/25, SD-T39. Each rejected binary is otherwise
// validated by wit-component and has a legal top-level contract.
#[test]
fn inspect_does_not_certify_abi_and_failed_compilation_returns_its_permit() {
    let engine = engine(CompilationLimits {
        max_compiled_components: 1,
        max_concurrent_compilations: 1,
        ..Default::default()
    });
    let mut retained_errors = Vec::new();
    for (from, to) in [
        ("@0.2.0", "@0.2.1"),
        ("unknown-import,", "wrong-case,"),
        ("application(list<u8>)", "application(string)"),
        (
            "name: string, version: string",
            "version: string, name: string",
        ),
        ("stop: func() -> result<_, call-error>;", ""),
        ("result<bool, call-error>", "result<u32, call-error>"),
        ("import host;", "import host; import foreign: func();"),
        ("interface host {", "interface host { extra: func();"),
        ("interface guest {", "interface guest { extra: func();"),
    ] {
        let wit = WIT.replace(from, to);
        assert_ne!(wit, WIT);
        let bytes = binary(&wit);
        engine.inspect(&bytes).unwrap();
        let Err(error) = engine.compile(&bytes) else {
            panic!("accepted {from} -> {to}")
        };
        retained_errors.push(error);
        drop(engine.compile(&binary(WIT)).unwrap());
    }
    let extra = binary(&WIT.replace("export guest;", "export guest; export extra: func();"));
    drop(engine.compile(&extra).unwrap());
    drop(retained_errors);
}

// EA-T03/10/12/21/24
#[test]
fn input_and_contract_limits_are_inclusive_and_compile_can_be_disabled() {
    let bytes = binary(WIT);
    let mut config = EngineConfig::default();
    config.compilation.max_component_bytes = bytes.len();
    config.contract.max_contract_bytes = EMPTY.len();
    let exact = Engine::with_config(config.clone()).unwrap();
    exact.inspect(&bytes).unwrap();
    drop(exact.compile(&bytes).unwrap());
    let mut small = config.clone();
    small.compilation.max_component_bytes -= 1;
    reject(&Engine::with_config(small).unwrap(), &bytes);
    config.contract.max_contract_bytes -= 1;
    reject(&Engine::with_config(config).unwrap(), &bytes);
    let mut invalid = EngineConfig::default();
    invalid.compilation.max_component_bytes = 0;
    assert!(Engine::with_config(invalid).is_err());
    for limits in [
        CompilationLimits {
            max_compiled_components: 0,
            ..Default::default()
        },
        CompilationLimits {
            max_compiled_source_bytes: 0,
            ..Default::default()
        },
        CompilationLimits {
            max_concurrent_compilations: 0,
            ..Default::default()
        },
        CompilationLimits {
            max_compiled_source_bytes: bytes.len() - 1,
            ..Default::default()
        },
    ] {
        let disabled = engine(limits);
        disabled.inspect(&bytes).unwrap();
        assert!(disabled.compile(&bytes).is_err());
    }
}

// EA-T04/16/21/26/27/32/33
#[test]
fn independent_compilations_charge_twice_and_references_share_one_permit() {
    let bytes = binary(WIT);
    for limits in [
        CompilationLimits {
            max_compiled_components: 2,
            max_concurrent_compilations: 1,
            ..Default::default()
        },
        CompilationLimits {
            max_compiled_source_bytes: 2 * bytes.len(),
            max_concurrent_compilations: 1,
            ..Default::default()
        },
    ] {
        let shared = engine(limits.clone());
        let clone = shared.clone();
        let first = shared.compile(&bytes).unwrap();
        let reference = first.clone();
        let history = first.info().clone();
        let second = clone.compile(&bytes).unwrap();
        drop(first);
        if limits.max_compiled_components == 2 {
            assert!(matches!(
                shared.compile(&bytes),
                Err(CompileError::ObjectLimit)
            ));
        } else {
            assert!(matches!(
                shared.compile(&bytes),
                Err(CompileError::SourceLimit)
            ));
        }
        let inspection = clone.inspect(&bytes).unwrap();
        drop(engine(limits).compile(&bytes).unwrap());
        drop(reference);
        let third = clone.compile(&bytes).unwrap();
        assert!(shared.compile(&bytes).is_err());
        assert_eq!(third.info().digest(), history.digest());
        assert_eq!(second.info().digest(), inspection.digest());
        drop((second, third));
        drop(shared.compile(&bytes).unwrap());
    }
}

// EA-T09/22
#[test]
fn simultaneous_last_permit_is_granted_only_once() {
    fn thread_safe<T: Send + Sync>() {}
    thread_safe::<Engine>();
    thread_safe::<Component>();
    let bytes = binary(WIT);
    let engine = engine(CompilationLimits {
        max_compiled_components: 1,
        max_concurrent_compilations: 4,
        ..Default::default()
    });
    let gate = Barrier::new(4);
    let winners = std::thread::scope(|scope| {
        let handles = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    gate.wait();
                    engine.compile(&bytes).ok()
                })
            })
            .collect::<Vec<_>>();
        handles
            .into_iter()
            .filter_map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(winners.len(), 1);
    assert!(engine.compile(&bytes).is_err());
    drop(winners);
    drop(engine.compile(&bytes).unwrap());
}

// EA-T19. Keep the valid ABI identical and vary only the nested memory flag.
#[test]
fn even_unused_core_modules_cannot_declare_shared_memory() {
    let engine = Engine::new().unwrap();
    for shared in [false, true] {
        let mut memory = wasm_encoder::MemorySection::new();
        memory.memory(wasm_encoder::MemoryType {
            minimum: 1,
            maximum: Some(1),
            memory64: false,
            shared,
            page_size_log2: None,
        });
        let mut core = wasm_encoder::Module::new();
        core.section(&memory);
        let mut bytes = binary(WIT);
        ModuleSection(&core).append_to_component(&mut bytes);
        wasmparser::Validator::new().validate_all(&bytes).unwrap();
        if shared {
            assert!(engine.compile(&bytes).is_err());
        } else {
            drop(engine.compile(&bytes).unwrap());
        }
    }
}
