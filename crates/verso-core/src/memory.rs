//! Return free heap pages after dropping a book, its page buffers or a dictionary.
//! Otherwise glibc can leave 4–9 MiB resident until the same arena sees use again.

pub(crate) fn release_freed_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let started = std::time::Instant::now();
        // SAFETY: malloc_trim only returns free heap pages to the system.
        unsafe { libc::malloc_trim(0) };
        log::debug!("freed memory released in {:?}", started.elapsed());
    }
    #[cfg(target_os = "android")]
    {
        // Bionic's <malloc.h>. The libc crate doesn't bind mallopt on Android.
        unsafe extern "C" {
            fn mallopt(option: libc::c_int, value: libc::c_int) -> libc::c_int;
        }
        const M_PURGE: libc::c_int = -101;
        // SAFETY: mallopt exists from API 26. M_PURGE only releases free pages
        // and ignores the value. Before API 28 the option is unsupported.
        unsafe { mallopt(M_PURGE, 0) };
    }
}
