use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::ext::IdentExt;
use syn::parse2;

use crate::internal::syntax::RegisterDefinitionDecl;

mod definition;

pub(in crate::internal) fn run(input: TokenStream) -> TokenStream {
    parse2::<RegisterDefinitionDecl>(input)
        .and_then(|decl| {
            let body = definition::expand(&decl)?;
            let facade = crate::internal::crate_path::facade()?;
            let ast = super::ast::register(&decl, &facade);
            let leaf = register_leaf(&decl.name, &facade);
            Ok(quote!(#body #ast #leaf))
        })
        .unwrap_or_else(syn::Error::into_compile_error)
}

pub(in crate::internal) fn variant(name: &syn::Ident) -> syn::Ident {
    let converted = name
        .unraw()
        .to_string()
        .split('_')
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect::<String>();
    syn::parse_str::<syn::Ident>(&converted).unwrap_or_else(|_| name.unraw())
}

fn register_leaf(marker: &syn::Ident, facade: &TokenStream) -> TokenStream {
    let root = format_ident!("__{}Root", marker);
    quote! {
        impl #facade::RegisterLeaf for #marker {
            type Field = u16;
            const DEFINITION: #facade::RegisterDefinition<u16> = Self::SPEC;
        }
        impl<#root> #facade::StaticPath<#root> for #marker {
            type At = #facade::RegisterRef<#root, Self>;
            fn at(base: usize) -> ::core::option::Option<Self::At> { #facade::RegisterRef::at(base) }
        }
    }
}
