use super::*;
use std::{
    fs::OpenOptions,
    io::{Cursor, Write},
};

struct ReadFn<F>(F);

impl<F: FnMut(&mut [u8]) -> io::Result<usize>> Read for ReadFn<F> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        (self.0)(out)
    }
}

// SD-T45. Read the same opened file before and after an append. The original
// metadata and a short successful read do not establish EOF.
#[test]
fn growth_after_the_first_read_is_detected_and_charged_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("growing.wasm");
    std::fs::write(&path, b"1234").unwrap();
    let mut source = File::open(&path).unwrap();
    assert_eq!(source.metadata().unwrap().len(), 4);
    let mut first = true;
    let growing = ReadFn(|out: &mut [u8]| {
        let count = source.read(out)?;
        if first {
            assert_eq!(count, 4);
            OpenOptions::new()
                .append(true)
                .open(&path)?
                .write_all(b"5678900000")?;
            first = false;
        }
        Ok(count)
    });
    let mut reader = SourceReader::new(ReadLimits {
        max_component_bytes: 8,
        max_total_read_bytes: 16,
        max_retained_source_bytes: 9,
    })
    .unwrap();
    let result = reader.read_component(growing, |_| panic!("inspected after file growth"));
    assert!(matches!(
        result,
        Err(ReadError::TooLarge {
            limit: 8,
            at_least: 9
        })
    ));
    assert_eq!(source.metadata().unwrap().len(), 14);
    assert_eq!(reader.bytes_read(), 9);
}

// SD-T46. An input which ultimately fails still consumes its actual read
// bytes, and EINTR is retried without minting a second budget.
#[test]
fn io_failure_after_partial_read_consumes_its_budget() {
    let mut step = 0;
    let failed = ReadFn(|out: &mut [u8]| {
        step += 1;
        match step {
            1 => Err(io::ErrorKind::Interrupted.into()),
            2 => Cursor::new(b"abc").read(out),
            3 => Err(io::ErrorKind::InvalidData.into()),
            _ => unreachable!(),
        }
    });
    let mut reader = SourceReader::new(ReadLimits {
        max_component_bytes: 8,
        max_total_read_bytes: 5,
        max_retained_source_bytes: 9,
    })
    .unwrap();
    let result = reader.read_component(failed, |_| panic!("inspected failed source"));
    assert!(
        matches!(result, Err(ReadError::Io(error)) if error.kind() == io::ErrorKind::InvalidData)
    );
    assert_eq!(reader.bytes_read(), 3);
    let result = reader.read_component(&b"defgh"[..], |_| panic!("inspected partial source"));
    assert!(matches!(
        result,
        Err(ReadError::BudgetExhausted { limit: 5, read: 5 })
    ));
    assert_eq!(reader.bytes_read(), 5);
}
