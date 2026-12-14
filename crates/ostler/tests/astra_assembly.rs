//! Pure planning uses real inspected descriptors. No Runtime or Driver is created.
#![cfg(feature = "assembly")]

use ostler::{
    ComponentInfo, Engine,
    assembly::{
        AssemblyError, AssemblyPlan, AssemblyRequest, BindingDirective, Candidate, PlanningLimits,
        resolve,
    },
    runtime::{BatchKey, BindingTarget, Label},
};
use serde_json::{Value, json};

#[path = "astra_assembly/budgets.rs"]
mod budgets;
#[path = "astra_assembly/static_cases.rs"]
mod static_cases;

fn key(name: &str) -> BatchKey {
    BatchKey::new(name).unwrap()
}

fn inspect(engine: &Engine, imports: Vec<Value>, exports: Vec<Value>) -> ComponentInfo {
    let data =
        serde_json::to_vec(&json!({"schema":1,"imports":imports,"exports":exports})).unwrap();
    let mut binary = wasm_encoder::Component::new();
    binary.section(&wasm_encoder::CustomSection {
        name: "ostler.contract".into(),
        data: data.into(),
    });
    engine.inspect(&binary.finish()).unwrap()
}

fn member(name: &str, info: &ComponentInfo) -> Candidate {
    Candidate {
        key: key(name),
        label: None,
        info: info.clone(),
        directives: vec![],
    }
}

fn request(candidates: Vec<Candidate>, roots: &[&str]) -> AssemblyRequest {
    AssemblyRequest {
        candidates,
        existing: vec![],
        roots: roots.iter().map(|name| key(name)).collect(),
    }
}

fn plan(candidates: Vec<Candidate>, roots: &[&str]) -> Result<AssemblyPlan, AssemblyError> {
    resolve(request(candidates, roots), &PlanningLimits::default())
}

fn export(name: &str, version: &str, methods: &[&str]) -> Value {
    json!({"name":name, "version":version, "methods":methods})
}

fn import(name: &str, requirement: &str) -> Value {
    json!({"alias":"data","name":name,"version":"1.0.0+red","methods":["read","write"],"requirement":requirement})
}

fn provider(engine: &Engine) -> ComponentInfo {
    inspect(
        engine,
        vec![],
        vec![export("store", "1.0.0+red", &["read", "write", "delete"])],
    )
}

fn consumer(engine: &Engine, requirement: &str) -> ComponentInfo {
    inspect(engine, vec![import("store", requirement)], vec![])
}
