use super::*;

fn resource(uuid: &str) -> OwnedResource {
    OwnedResource {
        run_id: "run".into(),
        project_id: "project".into(),
        platform_id: "local".into(),
        provider: Some(ProviderKind::Local),
        student_id: "student".into(),
        uuid: uuid.into(),
        state: "active".into(),
        details: OwnedResource::fields(&LocalResource::of(uuid).unwrap()).unwrap(),
    }
}

const ONE: &str = "018f0000-0000-7000-8000-000000000001";
const TWO: &str = "018f0000-0000-7000-8000-000000000002";

#[test]
fn a_record_can_only_name_the_folder_and_the_processes_of_its_id() {
    let valid = resource(ONE);
    assert!(verify_ownership(&valid, None).is_ok());
    assert!(verify_ownership(&valid, Some(&valid)).is_ok());

    let mut other = resource(ONE);
    other.details = resource(TWO).details;
    assert!(verify_ownership(&other, None).is_err());

    let mut virtual_machine = resource(ONE);
    virtual_machine.provider = Some(ProviderKind::KvmAlpine);
    assert!(verify_ownership(&virtual_machine, None).is_err());

    for uuid in ["../../../home", "", "018F0000-0000-7000-8000-000000000001"] {
        assert!(LocalResource::of(uuid).is_err(), "{uuid}");
    }
}

#[test]
fn a_link_in_the_path_stops_the_cleanup() {
    let root = tempfile::tempdir().unwrap();
    let run = root.path().canonicalize().unwrap();
    let personal = run.join("personal");
    fs::create_dir_all(personal.join(ONE)).unwrap();
    fs::create_dir(run.join("runtime")).unwrap();
    let folder = run.join(FOLDER).join(ONE);
    // Nothing was created yet.
    assert!(check_owner(&run, &folder).is_ok());

    std::os::unix::fs::symlink(&personal, run.join(FOLDER)).unwrap();
    assert!(check_owner(&run, &folder).is_err());

    fs::remove_file(run.join(FOLDER)).unwrap();
    fs::create_dir_all(&folder).unwrap();
    assert!(check_owner(&run, &folder).is_ok());
}

#[test]
fn too_little_space_is_an_error() {
    let root = tempfile::tempdir().unwrap();
    assert!(check_space(root.path(), 0).is_ok());
    assert!(check_space(root.path(), u32::MAX).is_err());
}
