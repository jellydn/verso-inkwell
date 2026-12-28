//! Safe access to EPUB identifiers on a live, exclusively borrowed document.
use super::*;
use std::cell::Cell;
use std::ffi::{CStr, CString};

fn string(f: impl Fn(*mut c_char, c_int) -> c_int) -> Option<String> {
    let mut buf = vec![0; 128];
    let n = usize::try_from(f(buf.as_mut_ptr().cast(), buf.len() as c_int)).ok()?;
    if n > 1 << 20 {
        return None;
    }
    if n >= buf.len() {
        buf.resize(n + 1, 0);
        if f(buf.as_mut_ptr().cast(), buf.len() as c_int) != n as c_int {
            return None;
        }
    }
    buf.truncate(n);
    String::from_utf8(buf).ok()
}

/// `VERSO_CRE_ID_WHOLE`: what `id_share` counts a whole element as.
pub const ID_WHOLE: u32 = 1_000_000;

pub struct ResolvedId {
    pub start: String,
    pub end: String,
    pub first_page: usize,
    pub last_page: usize,
}

impl VersoCreDoc {
    pub fn resolve_id(&mut self, spine: usize, id: &str) -> Option<ResolvedId> {
        let id = CString::new(id).ok()?;
        let mut last = 0;
        let first = unsafe { verso_cre_resolve_id(self, spine.try_into().ok()?, id.as_ptr(), &mut last) };
        let first_page = first.try_into().ok()?;
        let doc = self as *mut Self;
        let field = |key| string(|buf, len| unsafe { verso_cre_selection_text(doc, key, buf, len) });
        Some(ResolvedId {
            start: field(VERSO_CRE_SELECTION_START)?,
            end: field(VERSO_CRE_SELECTION_END)?,
            first_page,
            last_page: last.try_into().ok()?,
        })
    }

    /// Sets the selection geometry for the visible part of the target.
    pub fn id_geometry(&mut self, page: usize, spine: usize, id: &str) -> Option<usize> {
        let id = CString::new(id).ok()?;
        let n = unsafe { verso_cre_id_geometry(self, page.try_into().ok()?, spine.try_into().ok()?, id.as_ptr()) };
        n.try_into().ok()
    }

    /// The share of the target's characters before `page`, up to `ID_WHOLE`.
    /// None for a missing target or a page without a range.
    pub fn id_share(&mut self, page: usize, spine: usize, id: &str) -> Option<u32> {
        let id = CString::new(id).ok()?;
        let share = unsafe { verso_cre_id_share(self, page.try_into().ok()?, spine.try_into().ok()?, id.as_ptr()) };
        share.try_into().ok()
    }

    /// The innermost id around `position` that is `wanted`, or the first one
    /// after it, up to the spine item `last`. `wanted` must not panic.
    pub fn nearest_id(
        &mut self,
        position: &str,
        last: usize,
        wanted: &dyn Fn(usize, &str) -> bool,
    ) -> Option<(usize, String)> {
        unsafe extern "C" fn ask(context: *const c_void, spine: c_int, id: *const c_char) -> c_int {
            // SAFETY: `context` is the `wanted` below, which outlives the call; `id` is a C string.
            let (wanted, id) = unsafe { (*context.cast::<&dyn Fn(usize, &str) -> bool>(), CStr::from_ptr(id)) };
            let asked = usize::try_from(spine).ok().zip(id.to_str().ok());
            asked.is_some_and(|(spine, id)| wanted(spine, id)).into()
        }
        let position = CString::new(position).ok()?;
        let last = last.try_into().ok()?;
        let context = (&raw const wanted).cast();
        let spine = Cell::new(0);
        let doc = self as *mut Self;
        let id = string(|buf, len| unsafe {
            verso_cre_nearest_id(doc, position.as_ptr(), last, ask, context, spine.as_ptr(), buf, len)
        })?;
        Some((spine.get().try_into().ok()?, id))
    }

    pub fn page_ids(&mut self, page: usize) -> Vec<(usize, String)> {
        let Ok(page) = page.try_into() else { return Vec::new() };
        let n = unsafe { verso_cre_page_ids(self, page) };
        let doc = self as *mut Self;
        (0..n)
            .filter_map(|i| {
                let spine = Cell::new(0);
                let id = string(|buf, len| unsafe { verso_cre_page_id(doc, i, spine.as_ptr(), buf, len) })?;
                Some((spine.get().try_into().ok()?, id))
            })
            .collect()
    }
}
