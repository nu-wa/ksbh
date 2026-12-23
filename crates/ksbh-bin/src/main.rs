//! ksbh - A kubernetes first reverse proxy
//!
//! `ksbh` is a Kubernetes first reverse proxy built on [`pingora`](https://github.com/cloudflare/pingora).
//!

#[cfg(any(
    all(feature = "alloc-mimalloc", feature = "alloc-jemalloc"),
    all(feature = "alloc-mimalloc", feature = "alloc-snmalloc"),
    all(feature = "alloc-mimalloc", feature = "alloc-system"),
    all(feature = "alloc-jemalloc", feature = "alloc-snmalloc"),
    all(feature = "alloc-jemalloc", feature = "alloc-system"),
    all(feature = "alloc-snmalloc", feature = "alloc-system"),
))]
compile_error!(
    "enable exactly one allocator feature: alloc-mimalloc, alloc-jemalloc, alloc-snmalloc or alloc-system"
);
#[cfg(not(any(
    feature = "alloc-mimalloc",
    feature = "alloc-jemalloc",
    feature = "alloc-snmalloc",
    feature = "alloc-system"
)))]
compile_error!(
    "enable one allocator feature: alloc-mimalloc, alloc-jemalloc, alloc-snmalloc or alloc-system"
);
#[cfg(all(feature = "profiling-heap", not(feature = "alloc-jemalloc")))]
compile_error!("profiling-heap requires alloc-jemalloc");

#[cfg(feature = "alloc-mimalloc")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(feature = "alloc-jemalloc")]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[cfg(feature = "alloc-snmalloc")]
#[global_allocator]
static GLOBAL: snmalloc_rs::SnMalloc = snmalloc_rs::SnMalloc;

#[cfg(all(feature = "profiling-heap", target_env = "gnu"))]
#[unsafe(export_name = "malloc_conf")]
#[expect(
    non_upper_case_globals,
    reason = "jemalloc looks this symbol up by name"
)]
pub static malloc_conf: &[u8] = b"prof:true,prof_active:true,lg_prof_sample:19\0";

fn main() -> anyhow::Result<()> {
    // mimalloc keeps freed memory for a while by default. Compiling modules and traffic spikes
    // free a lot at once, and KSBH then sat at more than twice the memory it uses.
    #[cfg(feature = "alloc-mimalloc")]
    if ::std::env::var_os("MIMALLOC_PURGE_DELAY").is_none() {
        // `mi_option_purge_delay` in mimalloc v2, which the bindings do not name.
        const PURGE_DELAY: libmimalloc_sys::mi_option_t = 15;
        // SAFETY: sets an integer option of the allocator. Any option and value are valid input.
        unsafe { libmimalloc_sys::mi_option_set(PURGE_DELAY, 0) };
    }

    ksbh::run()
}
