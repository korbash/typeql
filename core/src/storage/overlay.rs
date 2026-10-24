//! Immutable disk foundation plus sparse private pages. A context never copies
//! the complete database and never writes into its foundation.
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
const PAGE: u64 = 4096;
#[derive(Debug)]
pub struct Snapshot {
    file: Mutex<Option<File>>,
    path: PathBuf,
    length: u64,
    live: Option<File>,
}
impl Snapshot {
    /// The owner serializes capture with all writes to the saved database.
    pub fn capture(source: &Path, path: &Path) -> io::Result<Arc<Self>> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let live = fs::OpenOptions::new()
            .write(true)
            .read(true)
            .create_new(true)
            .open(format!("{}.live", path.display()))?;
        live.lock()?;
        let length = match fs::copy(source, path) {
            Ok(length) => length,
            Err(error) => {
                drop(live);
                let _ = fs::remove_file(format!("{}.live", path.display()));
                return Err(error);
            }
        };
        Ok(Arc::new(Self {
            file: Mutex::new(Some(File::open(path)?)),
            path: path.into(),
            length,
            live: Some(live),
        }))
    }
    pub fn bytes(&self) -> u64 {
        self.length
    }
    fn read(&self, offset: u64, out: &mut [u8]) -> io::Result<()> {
        let mut file = self.file.lock().unwrap();
        let file = file.as_mut().unwrap();
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(out)
    }
}
impl Drop for Snapshot {
    fn drop(&mut self) {
        self.file.get_mut().unwrap().take();
        self.live.take();
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_file(format!("{}.live", self.path.display()));
    }
}
#[derive(Debug)]
struct Private {
    file: Option<File>,
    pages: BTreeSet<u64>,
    length: u64,
    base_limit: u64,
}
#[derive(Debug)]
struct Inner {
    base: Arc<Snapshot>,
    path: PathBuf,
    private: Mutex<Private>,
}
impl Drop for Inner {
    fn drop(&mut self) {
        self.private.get_mut().unwrap().file.take();
        let _ = fs::remove_file(&self.path);
    }
}
#[derive(Clone, Debug)]
pub(crate) struct Backend(Arc<Inner>);
impl Backend {
    pub(crate) fn new(base: Arc<Snapshot>, path: &Path) -> io::Result<Self> {
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)?;
        file.set_len(base.length)?;
        Ok(Self(Arc::new(Inner {
            private: Mutex::new(Private {
                file: Some(file),
                pages: BTreeSet::new(),
                length: base.length,
                base_limit: base.length,
            }),
            base,
            path: path.into(),
        })))
    }
    pub(crate) fn bytes(&self) -> u64 {
        self.0.private.lock().unwrap().pages.len() as u64 * PAGE
    }
    fn page(&self, private: &mut Private, page: u64, out: &mut [u8]) -> io::Result<()> {
        out.fill(0);
        let offset = page * PAGE;
        if private.pages.contains(&page) {
            let count = out
                .len()
                .min(private.length.saturating_sub(offset) as usize);
            let file = private.file.as_mut().unwrap();
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(&mut out[..count])?;
        } else {
            let count = out
                .len()
                .min(private.base_limit.saturating_sub(offset) as usize);
            if count > 0 {
                self.0.base.read(offset, &mut out[..count])?;
            }
        }
        Ok(())
    }
}
impl redb::StorageBackend for Backend {
    fn len(&self) -> io::Result<u64> {
        Ok(self.0.private.lock().unwrap().length)
    }
    fn read(&self, offset: u64, out: &mut [u8]) -> io::Result<()> {
        let mut private = self.0.private.lock().unwrap();
        if offset
            .checked_add(out.len() as u64)
            .is_none_or(|end| end > private.length)
        {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut position = 0;
        let mut buffer = [0; PAGE as usize];
        while position < out.len() {
            let at = offset + position as u64;
            let within = (at % PAGE) as usize;
            let count = (PAGE as usize - within).min(out.len() - position);
            self.page(&mut private, at / PAGE, &mut buffer)?;
            out[position..position + count].copy_from_slice(&buffer[within..within + count]);
            position += count;
        }
        Ok(())
    }
    fn write(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        let mut private = self.0.private.lock().unwrap();
        if offset
            .checked_add(data.len() as u64)
            .is_none_or(|end| end > private.length)
        {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut position = 0;
        let mut buffer = [0; PAGE as usize];
        while position < data.len() {
            let at = offset + position as u64;
            let page = at / PAGE;
            let within = (at % PAGE) as usize;
            let count = (PAGE as usize - within).min(data.len() - position);
            self.page(&mut private, page, &mut buffer)?;
            buffer[within..within + count].copy_from_slice(&data[position..position + count]);
            let count_on_disk =
                (PAGE as usize).min(private.length.saturating_sub(page * PAGE) as usize);
            let file = private.file.as_mut().unwrap();
            file.seek(SeekFrom::Start(page * PAGE))?;
            file.write_all(&buffer[..count_on_disk])?;
            private.pages.insert(page);
            position += count;
        }
        Ok(())
    }
    fn set_len(&self, length: u64) -> io::Result<()> {
        let mut private = self.0.private.lock().unwrap();
        private.file.as_ref().unwrap().set_len(length)?;
        if length < private.length {
            private.base_limit = private.base_limit.min(length);
            private.pages.retain(|page| page * PAGE < length);
        }
        private.length = length;
        Ok(())
    }
    fn sync_data(&self) -> io::Result<()> {
        self.0
            .private
            .lock()
            .unwrap()
            .file
            .as_ref()
            .unwrap()
            .sync_data()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use redb::StorageBackend;
    #[test]
    fn private_pages_do_not_change_siblings_or_restore_truncated_bytes() {
        let root = std::env::temp_dir().join(format!("typeql-pages-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let source = root.join("source");
        fs::write(&source, vec![17; 32768]).unwrap();
        let base = Snapshot::capture(&source, &root.join("base")).unwrap();
        let a = Backend::new(base.clone(), &root.join("a")).unwrap();
        let b = Backend::new(base.clone(), &root.join("b")).unwrap();
        a.write(4094, &[1, 2, 3, 4]).unwrap();
        let mut out = [0; 4];
        b.read(4094, &mut out).unwrap();
        assert_eq!(out, [17; 4]);
        a.read(4094, &mut out).unwrap();
        assert_eq!(out, [1, 2, 3, 4]);
        assert_eq!(a.bytes(), 8192);
        a.set_len(4095).unwrap();
        a.set_len(32768).unwrap();
        a.read(4094, &mut out).unwrap();
        assert_eq!(out, [1, 0, 0, 0]);
        a.write(32767, &[9]).unwrap();
        b.read(32767, &mut out[..1]).unwrap();
        assert_eq!(out[0], 17);
        drop((a, b, base));
        fs::remove_dir_all(root).unwrap();
    }
}
