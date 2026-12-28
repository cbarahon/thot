//! Complete the small plans written in the tests with what they do not care about.
use serde_json::{Value, json};
use thot_core::{
    on_demand::frozen::{Binding, FrozenPlan, Node, SavedPlan, Student},
    sandbox_contracts::planning::Operation,
};

/// Read a plan from its `plan` object, with values for the fields that it does not have.
pub(crate) fn plan(plan: Value) -> FrozenPlan {
    FrozenPlan::read(&complete(plan)).unwrap()
}

/// Do the same with a document that has a `plan` object.
pub(crate) fn document(mut document: Value) -> Value {
    document["plan"] = complete(document["plan"].take());
    document
}

pub(crate) fn saved(value: Value) -> SavedPlan {
    SavedPlan::new(document(value)).unwrap()
}

pub(crate) fn nodes(nodes: Value) -> Vec<Node> {
    plan(json!({ "nodes": nodes })).nodes
}

pub(crate) fn node(node: Value) -> Node {
    nodes(json!([node])).remove(0)
}

pub(crate) fn operation(id: &str, operation: Value) -> Operation {
    let mut operations = plan(json!({"operations":{id: operation}})).operations;
    operations.remove(id).unwrap()
}

pub(crate) fn student(properties: Value) -> Student {
    let students = json!([{"student_id":"student","properties":properties}]);
    plan(json!({ "students": students })).students.remove(0)
}

pub(crate) fn bindings(bindings: Value) -> std::collections::BTreeMap<String, Binding> {
    serde_json::from_value(bindings).unwrap()
}

fn complete(mut plan: Value) -> Value {
    let binary = json!({"package":"program","build":"test","sha256":""});
    fill(
        &mut plan,
        json!({
            "project_id":"project", "group":"demo", "platform_id":"platform",
            "platform":{
                "id":"kvm-alpine", "provider":binary, "engine":binary, "agent":binary,
                "capabilities":[], "risks":[]
            },
            "profile":{"kind":"kvm-alpine"},
            "settings":{
                "runtime":{
                    "host_command_timeout_seconds":10, "guest_boot_timeout_seconds":10,
                    "transfer_timeout_seconds":10
                },
                "delivery":{"max_bytes":1024,"max_files":10},
                "platform":{
                    "input_mode":"transfer",
                    "resources":{"cpus":1,"memory_mib":512,"disk_gib":4},
                    "preparation":{"timeout_seconds":10}
                }
            },
            "operations":{}, "risks":[], "students":[], "nodes":[]
        }),
    );
    for node in plan["nodes"].as_array_mut().unwrap() {
        fill(
            node,
            json!({
                "operation":"bash/run", "parameters":{}, "requires":[],
                "settings":{
                    "timeout_seconds":5, "retries":0, "stdout_bytes":1024, "stderr_bytes":1024
                }
            }),
        );
    }
    let used: Vec<String> = plan["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["operation"].as_str().unwrap().to_owned())
        .collect();
    let operations = plan["operations"].as_object_mut().unwrap();
    for id in used {
        operations.entry(id).or_insert_with(|| json!({}));
    }
    for (id, operation) in operations {
        let implementation = if id.starts_with("delivery/") {
            "engine"
        } else {
            "native"
        };
        fill(
            operation,
            json!({
                "id":id, "implementation":implementation, "platform":"kvm-alpine",
                "capability":"module.native-args-context/v1", "abi":1, "binary":binary,
                "parameters":{}, "outputs":{}, "risks":[]
            }),
        );
    }
    for student in plan["students"].as_array_mut().unwrap() {
        let name = student["student_id"].clone();
        fill(student, json!({"name":name, "assignments":{}}));
        for assignment in student["assignments"].as_object_mut().unwrap().values_mut() {
            fill(
                assignment,
                json!({"source_directory":"deliveries","locator":"file:work"}),
            );
        }
    }
    plan
}

/// Add the missing fields of `defaults` to `value`, also inside its objects.
fn fill(value: &mut Value, defaults: Value) {
    if value.is_null() {
        *value = defaults;
        return;
    }
    if let (Value::Object(value), Value::Object(defaults)) = (value, defaults) {
        for (name, default) in defaults {
            fill(value.entry(name).or_insert(Value::Null), default);
        }
    }
}
