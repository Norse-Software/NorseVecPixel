//! SDK for Norse Vecpixel plugins (interface version 2, see `docs/PLUGINS.md`).
//!
//! Implement [`Plugin`] for a type, then call `export_plugin!(TheType);` once. The macro writes
//! the exported functions the program looks for (`nvp_abi_version`, `nvp_alloc`, `nvp_filter`,
//! `nvp_command`, `nvp_import`, `nvp_export`, `nvp_ai_build`, `nvp_ai_parse`). A plugin implements only
//! the parts its manifest lists; the others answer "not supported".
//!
//! Build for `wasm32-unknown-unknown` (no WASI: the module must import nothing).

pub mod abi;
pub mod ai;
pub mod command;

pub use abi::{Image, Picture};
pub use command::{
    Call, CommandInput, DocInfo, LayerInfo, LayerRef, Op, Pixels, Reply, SelectionMask,
};

/// What a plugin can do. Every method has a default that says "not supported", so a plugin
/// writes only what its `manifest.json` declares. `index` is the position in the manifest list.
pub trait Plugin: Default {
    /// Changes the pixels of `image` in place. `params` are the settings in manifest order.
    /// Return `Err(code)` (any non-zero number) when it cannot.
    fn filter(&mut self, _index: usize, _image: &mut Image, _params: &[f32]) -> Result<(), i32> {
        Err(1)
    }

    /// A menu command: read the document summary, answer with operations.
    fn command(&mut self, _index: usize, _input: &CommandInput) -> Reply {
        Reply::error("this plugin has no commands")
    }

    /// Reads a picture file. `None` = cannot read it.
    fn import(&mut self, _index: usize, _file: &[u8]) -> Option<Picture> {
        None
    }

    /// Writes a picture file. `None` = cannot.
    fn export(&mut self, _index: usize, _picture: &Picture, _params: &[f32]) -> Option<Vec<u8>> {
        None
    }

    /// An AI service: describe the request to send.
    fn ai_build(&mut self, _index: usize, _input: &ai::BuildInput) -> ai::BuildOutput {
        ai::BuildOutput::error("this plugin has no AI services")
    }

    /// An AI service: read the answer.
    fn ai_parse(&mut self, _index: usize, _input: &ai::ParseInput) -> ai::ParseOutput {
        ai::ParseOutput::error("this plugin has no AI services")
    }
}

/// Writes the exported functions for the plugin type `$p` (which must implement [`Plugin`]).
#[macro_export]
macro_rules! export_plugin {
    ($p:ty) => {
        thread_local! {
            static __NVP_PLUGIN: ::std::cell::RefCell<$p> = ::std::cell::RefCell::new(<$p>::default());
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn nvp_abi_version() -> i32 {
            $crate::abi::ABI_VERSION
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn nvp_alloc(len: i32) -> i32 {
            $crate::abi::alloc(len.max(0) as u32 as usize) as u32 as i32
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn nvp_filter(
            index: i32,
            ptr: i32,
            width: i32,
            height: i32,
            params_ptr: i32,
            param_count: i32,
        ) -> i32 {
            __NVP_PLUGIN.with(|p| {
                $crate::abi::call_filter(
                    &mut *p.borrow_mut(),
                    index as u32 as usize,
                    ptr as u32 as usize,
                    width as u32,
                    height as u32,
                    params_ptr as u32 as usize,
                    param_count as u32 as usize,
                )
            })
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn nvp_command(index: i32, in_ptr: i32, in_len: i32) -> i64 {
            __NVP_PLUGIN.with(|p| {
                $crate::abi::pack($crate::abi::call_command(
                    &mut *p.borrow_mut(),
                    index as u32 as usize,
                    in_ptr as u32 as usize,
                    in_len as u32 as usize,
                ))
            })
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn nvp_import(index: i32, in_ptr: i32, in_len: i32) -> i64 {
            __NVP_PLUGIN.with(|p| {
                $crate::abi::pack($crate::abi::call_import(
                    &mut *p.borrow_mut(),
                    index as u32 as usize,
                    in_ptr as u32 as usize,
                    in_len as u32 as usize,
                ))
            })
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn nvp_export(
            index: i32,
            ptr: i32,
            width: i32,
            height: i32,
            params_ptr: i32,
            param_count: i32,
        ) -> i64 {
            __NVP_PLUGIN.with(|p| {
                $crate::abi::pack($crate::abi::call_export(
                    &mut *p.borrow_mut(),
                    index as u32 as usize,
                    ptr as u32 as usize,
                    width as u32,
                    height as u32,
                    params_ptr as u32 as usize,
                    param_count as u32 as usize,
                ))
            })
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn nvp_ai_build(index: i32, in_ptr: i32, in_len: i32) -> i64 {
            __NVP_PLUGIN.with(|p| {
                $crate::abi::pack($crate::abi::call_ai_build(
                    &mut *p.borrow_mut(),
                    index as u32 as usize,
                    in_ptr as u32 as usize,
                    in_len as u32 as usize,
                ))
            })
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn nvp_ai_parse(index: i32, in_ptr: i32, in_len: i32) -> i64 {
            __NVP_PLUGIN.with(|p| {
                $crate::abi::pack($crate::abi::call_ai_parse(
                    &mut *p.borrow_mut(),
                    index as u32 as usize,
                    in_ptr as u32 as usize,
                    in_len as u32 as usize,
                ))
            })
        }
    };
}
