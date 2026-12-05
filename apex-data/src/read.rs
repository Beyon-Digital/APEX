//! Reading bars.

use crate::record::to_ns;
use crate::segment::Record;
use crate::{BarSize, Content, DataError, Store, StoredBar, Window};
use apex_refdata::InstrumentKey;

impl Store {
    /// The bars of `source` that open in `window`, of one instrument or size if asked, in order of
    /// opening time. Every segment is checked first.
    pub fn read_bars(
        &self,
        source: &str,
        instrument: Option<&InstrumentKey>,
        size: Option<BarSize>,
        window: &Window,
    ) -> Result<Vec<StoredBar>, DataError> {
        let (holds, segments) = self.verify(source)?;
        self.expect(source, holds, Content::Bars)?;
        let mut found = Vec::new();
        for segment in &segments {
            let scanned = self.read_verified(source, segment)?;
            for record in scanned.records {
                let Record::Bar {
                    instrument: at,
                    size: held,
                    bar,
                } = record
                else {
                    continue;
                };
                let key = &scanned.instruments[at];
                let wanted = instrument.is_none_or(|wanted| wanted == key)
                    && size.is_none_or(|wanted| wanted == held)
                    && window.holds(to_ns(bar.open_time).unwrap_or(u64::MAX));
                if wanted {
                    found.push(StoredBar {
                        instrument: key.clone(),
                        size: held,
                        bar,
                    });
                }
            }
        }
        found.sort_by_cached_key(|row| (row.bar.open_time, row.instrument.to_string(), row.size));
        Ok(found)
    }
}
