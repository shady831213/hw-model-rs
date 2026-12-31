use super::*;
use hw_model_schema::{
    Access, DynamicPath, RegisterLocation, RegisterMapSpec, RegisterRef, RegisterSpec,
    RepeatedRegisterBank, StaticPath,
};

register_schema! {
    #[short_description = "Discover lane count"]
    #[description = "Default details"]
    pub register Capability {
        width: 4, endian: Big, access: ReadOnly, reset: Zero(0), writable_mask: 0,
        fields: { present: 0..1, count: 8..16 },
    }
}
register_map! {
    pub map Discovery {
        alignment: 4,
        placements: [pub capability: Capability],
    }
}
register_map! {
    pub map Configurable(count: usize) {
        alignment: 8,
        placements: [
            pub global: Discovery,
            #[description = "One discovery bank"]
            pub head: Capability[1],
            pub lanes: LaneRegisters[count],
        ],
    }
}
register_map! {
    pub map Fabric(groups: usize, lanes: usize) {
        alignment: 8,
        placements: [
            pub admin: Configurable(groups) { offset: 16 },
            pub groups: Configurable(lanes)[groups],
            pub tail: ControlRegister,
        ],
    }
}

#[test]
fn discovery_keeps_the_declared_bank_shape_and_documentation() {
    let documentation = Configurable::HEAD.documentation();
    assert_eq!(documentation.description, Some("One discovery bank"));
    assert_eq!(documentation.short_description, Some("Discover lane count"));
    assert!(Configurable::HEAD.is_bank());
    let prefix = Configurable::hier();
    let capability: RegisterRef<Configurable, Capability> = prefix.global().capability();
    assert_eq!(capability.offset(), 0);
    assert_eq!(capability.definition(), Capability::SPEC);
    let value: CapabilityValues = capability.decode(&[0, 0, 7, 1]).unwrap();
    assert_eq!(value.raw(), 0x701);
    assert!(capability.decode(&[0; 3]).is_err());
    assert_eq!(prefix.head(0).unwrap().offset(), 4);
    assert!(prefix.head(1).is_none());

    let layout = Configurable::new(7).unwrap();
    assert!(layout.hier().head(1).is_none());
    let head = layout.hier().head(0).unwrap();
    assert_eq!(
        head.definition().documentation().description,
        Some("Default details")
    );
    let resolved = layout.resolve().unwrap();
    assert_eq!(
        resolved.banks().first().unwrap().documentation(),
        documentation
    );
}

#[test]
fn nested_addresses_follow_the_selected_configuration_and_original_root() {
    for (groups, lanes) in [(1, 1), (3, 2), (2, 5)] {
        let layout = Fabric::new(groups, lanes).unwrap();
        let resolved = layout.resolve().unwrap();
        let root = layout.hier();
        assert_eq!(root.admin().global().capability().offset(), 16);
        assert_eq!(root.tail().offset(), layout.tail().base());
        for i in 0..groups {
            let group = root.groups(i).unwrap();
            assert_eq!(Some(group.offset()), layout.groups().offset(i));
            for j in 0..lanes {
                let block = group.lanes(j).unwrap();
                let counter: RegisterRef<Fabric, CounterRegister> = block.counter();
                let offset = counter.offset();
                assert_eq!(offset, block.offset() + LaneRegisters::COUNTER.offset());
                let register = resolved.locate(offset).unwrap();
                assert_eq!(
                    register.path(),
                    format!("Fabric.groups[{i}].lanes[{j}].counter")
                );
                assert_eq!(register.definition(), counter.definition());
                assert!(resolved.locate(offset + 1).is_none());
            }
            assert!(group.lanes(lanes).is_none());
        }
        assert!(root.groups(groups).is_none());
        assert!(root.groups(usize::MAX).is_none());
    }
}

#[test]
fn declared_access_is_independent_of_the_callers_projection() {
    let layout = Configurable::new(2).unwrap();
    let control = layout.hier().lanes(1).unwrap().control();
    let map = layout.resolve().unwrap();
    let observer = map.project_access(|_| Some(Access::ReadOnly)).unwrap();
    let effective = observer.locate(control.offset()).unwrap().definition();
    assert_eq!(effective.access(), Access::ReadOnly);
    assert_eq!(effective.writable_mask(), 0);
    assert_eq!(control.definition().access(), Access::ReadWrite);
    assert_eq!(control.definition().writable_mask(), 0xffff_ffff);
    assert!(
        map.project_access(|_| None)
            .unwrap()
            .locate(control.offset())
            .is_none()
    );
}

#[test]
fn locations_agree_on_expanded_offsets_while_preserving_original_specs() {
    const MANUAL: RegisterMapSpec<u8> = RegisterMapSpec::new(
        64,
        &[],
        &[RepeatedRegisterBank::new(
            "lanes",
            8,
            2,
            16,
            &[RegisterSpec::place(1, "counter", 8, CounterRegister::SPEC)],
        )],
    );
    let offset = DeviceRegisters::hier().lanes(1).unwrap().counter().offset();
    assert_eq!(offset, 32);
    assert!(DeviceRegisters::hier().lanes(2).is_none());
    assert_eq!(LaneRegisters::hier().counter().offset(), 8);
    let first = DeviceRegisters::register(DeviceRegistersRegisterId::Lanes).unwrap();
    assert_eq!(first.offset(), 8);
    assert_eq!(first.definition(), ControlRegister::SPEC);
    assert_eq!(DeviceRegisters::locate(56).unwrap().offset(), 56);
    let generated = DeviceRegisters::locate(offset).unwrap();
    let manual = MANUAL.locate(offset).unwrap();
    assert_eq!(generated.offset(), offset);
    assert_eq!(manual.offset(), offset);
    let RegisterLocation::Repeated {
        register,
        instance: 1,
        ..
    } = generated
    else {
        panic!("expected second generated instance");
    };
    assert_eq!(register.offset(), offset);
    let RegisterLocation::Repeated {
        register,
        instance: 1,
        ..
    } = manual
    else {
        panic!("expected second manual instance");
    };
    assert_eq!(register.offset(), 8);
}

#[test]
fn paths_check_the_entire_extent_before_accepting_a_base() {
    let layout = Configurable::new(2).unwrap();
    let base = usize::MAX - layout.extent();
    assert!(<ConfigurableLayout as DynamicPath<Fabric>>::at(&layout, base + 1).is_none());
    let root = <ConfigurableLayout as DynamicPath<Fabric>>::at(&layout, base).unwrap();
    assert_eq!(root.lanes(1).unwrap().counter().offset(), usize::MAX - 8);
    assert!(<LaneRegisters as StaticPath<Fabric>>::at(usize::MAX).is_none());
    assert!(<ControlRegister as StaticPath<Fabric>>::at(usize::MAX).is_none());
    assert!(Configurable::new(usize::MAX).is_err());
}

register_map! {
    pub map CustomPrefix(count: usize) {
        alignment: 4,
        placements: [pub opaque: LocatedChild, pub info: Capability, pub slots: ControlRegister[count]],
    }
}

#[test]
fn an_opaque_layout_in_the_fixed_prefix_does_not_require_traversal() {
    assert_eq!(CustomPrefix::hier().info().offset(), 4);
    let layout = CustomPrefix::new(2).unwrap();
    assert_eq!(layout.hier().slots(1).unwrap().offset(), 12);
}

mod names {
    use super::{ControlRegister, DynamicPath, RegisterRef, register_map};

    mod core {}
    struct Option;
    struct Some;
    struct None;
    type __ConflictingRoot = ControlRegister;

    register_map! {
        pub map Conflicting(count: usize) {
            alignment: 4,
            placements: [pub r#offset: ControlRegister, pub r#hier: __ConflictingRoot[count]],
        }
    }

    #[test]
    fn placement_names_take_precedence_over_generated_helpers() {
        let _ = (Option, Some, None);
        let layout = Conflicting::new(2).unwrap();
        assert_eq!(layout.hier().count(), 2);
        let root = <ConflictingLayout as DynamicPath<Conflicting>>::at(&layout, 0).unwrap();
        assert_eq!(root.offset().offset(), 0);
        let register: RegisterRef<Conflicting, ControlRegister> = root.hier(1).unwrap();
        assert_eq!(register.offset(), 8);
        assert!(root.hier(2).is_none());
    }
}

register_map! {
    pub map Misaligned(count: usize) {
        alignment: 4,
        placements: [pub head: Capability { offset: 1 }, pub slots: ControlRegister[count]],
    }
}

#[test]
fn an_invalid_unused_prefix_preserves_the_constructor_error() {
    assert!(matches!(
        Misaligned::new(2),
        Err(hw_model_schema::RegisterBankError::Alignment)
    ));
    assert!(!hw_model_schema::RegisterMapPlacement::valid_prefix(
        &[Misaligned::HEAD],
        Misaligned::ALIGNMENT,
        usize::MAX,
    ));
}
