use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::ext::IdentExt;

use crate::internal::syntax::{OrderedMapDecl, OrderedPlacementDecl};

pub(super) fn expand(decl: &OrderedMapDecl, facade: &TokenStream, bound: bool) -> TokenStream {
    let marker = &decl.name;
    let root = root_parameter(decl);
    let view = format_ident!("{}Hier", marker);
    let visibility = &decl.visibility;
    let offset = (!has_placement(decl, "offset")).then(|| {
        quote! {
            #[doc = "Returns the byte offset of this block from the selected root."]
            pub const fn offset(&self) -> usize { self.base }
        }
    });
    let source = if bound { Source::Bound } else { Source::Fixed };
    let children = decl
        .placements
        .iter()
        .map(|placement| child(placement, marker, &root, facade, source));
    if !bound {
        return quote! {
            #[doc = "Typed register addresses in a fixed map."]
            #[derive(Debug, Clone, Copy)]
            #visibility struct #view<#root> {
                base: usize,
                root: ::core::marker::PhantomData<fn() -> #root>,
            }
            impl<#root> #view<#root> { #offset #(#children)* }
            impl<#root> #facade::StaticPath<#root> for #marker {
                type At = #view<#root>;
                fn at(base: usize) -> ::core::option::Option<Self::At> {
                    base.checked_add(Self::EXTENT)?;
                    ::core::option::Option::Some(#view { base, root: ::core::marker::PhantomData })
                }
            }
            impl #marker {
                #[doc = "Traverses register addresses relative to this map."]
                pub const fn hier() -> #view<Self> {
                    #view { base: 0, root: ::core::marker::PhantomData }
                }
            }
        };
    }

    let layout = format_ident!("{}Layout", marker);
    let prefix = format_ident!("{}Prefix", marker);
    let discovery = prefix_methods(decl, &root, facade);
    // Preserve existing layout.hier() placement accessors. DynamicPath::at
    // remains available even when that method name is already in use.
    let entry = (!has_placement(decl, "hier")).then(|| {
        quote! {
            impl #layout {
                #[doc = "Traverses register addresses with these bound instance counts."]
                pub const fn hier(&self) -> #view<'_, #marker> {
                    #view { layout: self, base: 0, root: ::core::marker::PhantomData }
                }
            }
        }
    });
    quote! {
        #[doc = "Address traversal over the fixed prefix available before binding."]
        #[derive(Debug, Clone, Copy)]
        #visibility struct #prefix<#root>(::core::marker::PhantomData<fn() -> #root>);
        impl<#root> #prefix<#root> { #discovery }
        impl #marker {
            #[doc = "Traverses the fixed prefix preceding the first parameterized placement."]
            pub const fn hier() -> #prefix<Self> {
                #prefix(::core::marker::PhantomData)
            }
        }
        #[doc = "Typed register addresses borrowing the configured layout."]
        #[derive(Debug, Clone, Copy)]
        #visibility struct #view<'a, #root> {
            layout: &'a #layout,
            base: usize,
            root: ::core::marker::PhantomData<fn() -> #root>,
        }
        impl<'a, #root> #view<'a, #root> { #offset #(#children)* }
        impl<#root> #facade::DynamicPath<#root> for #layout {
            type At<'a> = #view<'a, #root>;
            fn at(&self, base: usize) -> ::core::option::Option<Self::At<'_>> {
                base.checked_add(self.extent())?;
                ::core::option::Option::Some(#view {
                    layout: self, base, root: ::core::marker::PhantomData,
                })
            }
        }
        #entry
    }
}

// Avoid hiding a child type or the first segment of a qualified child path.
fn root_parameter(decl: &OrderedMapDecl) -> syn::Ident {
    let mut root = format_ident!("__{}Root", decl.name);
    while decl.placements.iter().any(|placement| {
        placement
            .definition
            .segments
            .first()
            .is_some_and(|s| s.ident.unraw() == root)
    }) {
        root = format_ident!("{}Root", root);
    }
    root
}

fn prefix_methods(decl: &OrderedMapDecl, root: &syn::Ident, facade: &TokenStream) -> TokenStream {
    let marker = &decl.name;
    let id = format_ident!("{}RegisterId", marker);
    let extent = decl
        .extent
        .map_or_else(|| quote!(usize::MAX), |(n, _)| quote!(#n));
    let prefix = decl
        .placements
        .iter()
        .take_while(|p| p.arguments.is_none() && p.count_parameter.is_none());
    let slots = prefix.clone().map(|p| super::placement_constant(&p.symbol));
    let methods = prefix.map(|p| child(p, marker, root, facade, Source::Prefix));
    // Evaluate only for a requested prefix path. An invalid constructor
    // remains callable and can still report its ordinary RegisterBankError.
    quote! {
        const __CHECK_PREFIX: () = assert!(
            #facade::RegisterMapPlacement::<#id>::valid_prefix(
                &[#(#marker::#slots),*], #marker::ALIGNMENT, #extent,
            ),
            "invalid fixed register map prefix",
        );
        #(#methods)*
    }
}

fn has_placement(decl: &OrderedMapDecl, name: &str) -> bool {
    decl.placements.iter().any(|p| p.symbol.unraw() == name)
}

#[derive(Clone, Copy)]
enum Source {
    Fixed,
    Prefix,
    Bound,
}

fn child(
    placement: &OrderedPlacementDecl,
    marker: &syn::Ident,
    root: &syn::Ident,
    facade: &TokenStream,
    source: Source,
) -> TokenStream {
    let visibility = &placement.visibility;
    let name = &placement.symbol;
    let definition = &placement.definition;
    let docs = placement.documentation.rust_docs();
    let constant = super::placement_constant(name);
    let (check, parent) = match source {
        Source::Prefix => (quote!(let () = Self::__CHECK_PREFIX;), quote!(0usize)),
        Source::Fixed | Source::Bound => (TokenStream::new(), quote!(self.base)),
    };
    // Keep the bound on this method, generic over the root. An opaque
    // RegisterLayout need not implement traversal to be placed in a map.
    let (requirement, output, at) = if placement.arguments.is_some() {
        let layout = super::layout_path(definition);
        let path = quote!(#facade::DynamicPath<#root>);
        (
            quote!(#layout: #path),
            quote!(<#layout as #path>::At<'a>),
            quote!(<#layout as #path>::at(self.layout.#name().child(), base)),
        )
    } else {
        let path = quote!(#facade::StaticPath<#root>);
        (
            quote!(#definition: #path),
            quote!(<#definition as #path>::At),
            quote!(<#definition as #path>::at(base)),
        )
    };

    if placement.bank {
        let local = if matches!(source, Source::Bound) {
            quote!(self.layout.#name().offset(index)?)
        } else {
            quote!({
                let slot = #marker::#constant;
                if index >= slot.count() { return ::core::option::Option::None; }
                #facade::checked_bank_offset(slot.offset(), index, slot.stride())?
            })
        };
        quote! {
            #docs
            #[doc = "Selects one bank instance or returns None for an out-of-range index."]
            #visibility fn #name(&self, index: usize) -> ::core::option::Option<#output>
            where #requirement {
                #check
                let base = #parent.checked_add(#local)?;
                #at
            }
        }
    } else {
        let local = if matches!(source, Source::Bound) {
            quote!(self.layout.#name().base())
        } else {
            quote!(#marker::#constant.offset())
        };
        quote! {
            #docs
            #[doc = "Descends into a child while retaining the original map root."]
            #visibility fn #name(&self) -> #output where #requirement {
                #check
                #parent.checked_add(#local).and_then(|base| #at)
                    .expect("validated child must fit in the containing layout")
            }
        }
    }
}
