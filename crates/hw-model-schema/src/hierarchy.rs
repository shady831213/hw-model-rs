use core::marker::PhantomData;

use crate::{RegisterDefinition, RegisterLayout, RegisterShape, SchemaCodecError};

/// A fixed layout that supports address traversal under a map `Root`.
///
/// Generated registers and fixed maps implement this trait. A custom
/// [`RegisterLayout`] can remain opaque. Its containing maps still expose
/// paths to their other children.
pub trait StaticPath<Root>: RegisterLayout {
    /// The address view or register reference at a placement of this layout.
    type At;

    /// Places this layout at a byte offset from the root.
    ///
    /// Implementations must return `Some` when `base + Self::EXTENT` fits
    /// in `usize` and `None` on overflow. The parent checks placement and
    /// bank membership before descending into a child.
    fn at(base: usize) -> Option<Self::At>;
}

/// A constructor-bound layout that supports address traversal under a map `Root`.
pub trait DynamicPath<Root>: RegisterShape {
    /// The address view borrowing the configured geometry.
    type At<'a>
    where
        Self: 'a;

    /// Places this layout at a byte offset from the root.
    ///
    /// Implementations must return `Some` when `base + self.extent()` fits
    /// in `usize` and `None` on overflow. This checks address arithmetic,
    /// without establishing membership in a particular device.
    fn at(&self, base: usize) -> Option<Self::At<'_>>;
}

/// An individual register with an offset-free definition.
pub trait RegisterLeaf: RegisterLayout {
    /// Field identity used in the definition.
    type Field: Copy + 'static;
    /// Original register declaration before any access projection.
    const DEFINITION: RegisterDefinition<Self::Field>;
}

/// A typed register address relative to `Root`, obtained by following `hier()`.
///
/// The root type distinguishes different map declarations. It cannot distinguish
/// two devices or two configurations of the same map. Keep this reference with
/// the configuration that supplied it. It owns no bytes and grants no access.
#[derive(Debug, Copy, Clone)]
pub struct RegisterRef<Root, R> {
    offset: usize,
    marker: PhantomData<fn() -> (Root, R)>,
}

impl<Root, R: RegisterLeaf> RegisterRef<Root, R> {
    /// Creates a reference for a leaf whose complete extent fits at this offset.
    #[doc(hidden)]
    pub const fn at(offset: usize) -> Option<Self> {
        if offset.checked_add(R::EXTENT).is_none() {
            return None;
        }
        Some(Self {
            offset,
            marker: PhantomData,
        })
    }

    /// Returns the byte offset from the selected map root.
    pub const fn offset(&self) -> usize {
        self.offset
    }

    /// Returns the declared definition, including physical access and fields.
    ///
    /// Role-specific restrictions belong to the caller's projected map.
    pub const fn definition(&self) -> RegisterDefinition<R::Field> {
        R::DEFINITION
    }

    /// Decodes a register value from the start of `bytes` using its declared byte order.
    ///
    /// Supply the leaf's own bytes. This method performs no I/O and does not
    /// add the root-relative offset to the input slice.
    pub fn decode(&self, bytes: &[u8]) -> Result<R::Value, SchemaCodecError> {
        R::decode(bytes)
    }
}

// A constructor-bound map can be queried before its constructor runs.
// Validate only its contiguous fixed prefix. Remaining geometry, including
// overlap with a variable-size placement, still belongs to the constructor.
impl<I: Copy> crate::RegisterMapPlacement<I> {
    #[doc(hidden)]
    pub const fn valid_prefix(mut slots: &[Self], alignment: usize, extent: usize) -> bool {
        while let [slot, rest @ ..] = slots {
            let Some(end) = slot.prefix_end(alignment) else {
                return false;
            };
            if end > extent {
                return false;
            }
            let mut others = rest;
            while let [other, tail @ ..] = others {
                let Some(other_end) = other.prefix_end(alignment) else {
                    return false;
                };
                if slot.offset() < other_end && other.offset() < end {
                    return false;
                }
                others = tail;
            }
            slots = rest;
        }
        true
    }

    const fn prefix_end(self, alignment: usize) -> Option<usize> {
        if self.extent() == 0
            || !self.alignment().is_power_of_two()
            || !alignment.is_multiple_of(self.alignment())
            || !self.offset().is_multiple_of(self.alignment())
        {
            return None;
        }
        let Some(stride) = crate::checked_align_up(self.extent(), self.alignment()) else {
            return None;
        };
        crate::checked_placement_end(self.offset(), self.count(), stride, self.extent())
    }
}
