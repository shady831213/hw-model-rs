use hw_model_schema::{RegisterRef, register_map, register_schema};

register_schema! { pub register Word {
    width: 4, endian: Little, access: ReadOnly,
    reset: Zero(0), writable_mask: 0, fields: {},
} }
register_map! { pub map Block {
    alignment: 4, placements: [pub word: Word],
} }
register_map! { pub map Device(count: usize) {
    alignment: 4, placements: [pub info: Block, pub rows: Block[count], pub tail: Block],
} }

fn main() {
    let prefix = Device::hier();
    let _: RegisterRef<Block, Word> = prefix.info().word();
    let _ = prefix.rows(0);
    let _ = prefix.tail();
}
