use apex_model::{Px, Qty};
use apex_refdata::{
    Currency, Instrument, InstrumentKey, InstrumentMaster, KiteExchange, MasterError, SkipReason,
    Venue,
};

fn key(text: &str) -> InstrumentKey {
    text.parse().unwrap()
}

const CSV: &str = "instrument_token,exchange_token,tradingsymbol,name,last_price,expiry,strike,tick_size,lot_size,instrument_type,segment,exchange\n\
738561,2885,RELIANCE,\"RELIANCE INDUSTRIES, LTD\",0,,0,0.05,1,EQ,NSE,NSE\n\
128083204,500325,RELIANCE,RELIANCE INDUSTRIES,0,,0,0.05,1,EQ,BSE,BSE\n\
256265,1001,NIFTY 50,NIFTY 50,0,,0,0,1,EQ,INDICES,NSE\n\
1,1,NIFTY26DECFUT,\"NIFTY\",0,2026-12-29,0,0.1,75,FUT,NFO-FUT,NFO\n\
2,2,NIFTY26DEC24000CE,\"NIFTY\",0,2026-12-29,24000,0.05,75,CE,NFO-OPT,NFO\n\
3,3,USDINR26DEC83.5PE,\"USDINR\",0,2026-12-29,83.5,0.0025,1,PE,CDS-OPT,CDS\n\
4,4,NOEXPIRY26DECFUT,\"NOEXPIRY\",0,,0,0.05,1,FUT,NFO-FUT,NFO\n\
5,5,BARE,,0,,0,,0,EQ,NSE,NSE\n\
6,6,ODD,ODD,0,,0,0.05,1,ZZ,NSE,NSE\n\
7,7,RELIANCE,AGAIN,0,,0,0.05,1,EQ,NSE,NSE\n";

#[test]
fn a_reference_holds_only_what_is_stated() {
    let bare = Instrument::new(key("EQ:XNSE:BARE"));
    assert_eq!(bare.name, None);
    assert_eq!((bare.tick_size, bare.lot_size), (None, None));
    assert_eq!((bare.multiplier, bare.currency.clone()), (None, None));

    let full = Instrument {
        currency: Some(Currency::new("usdt").unwrap()),
        multiplier: Some(Qty::from_int(1)),
        ..Instrument::new(key("PERP:BINANCE:BTC/USDT"))
    };
    assert_eq!(full.currency.unwrap().as_str(), "USDT");
    assert!(Currency::new("U$").is_err());
}

#[test]
fn ids_are_dense_and_survive_an_update() {
    let mut master = InstrumentMaster::new();
    let a = master.upsert(Instrument::new(key("EQ:XNSE:A")));
    let b = master.upsert(Instrument::new(key("EQ:XNSE:B")));
    assert_eq!((a.index(), b.index()), (0, 1));
    let again = master.upsert(Instrument {
        tick_size: Some("0.05".parse().unwrap()),
        ..Instrument::new(key("EQ:XNSE:A"))
    });
    assert_eq!(again, a);
    assert_eq!(master.len(), 2);
    assert_eq!(
        master.get(a).unwrap().tick_size,
        Some("0.05".parse().unwrap())
    );
    assert_eq!(master.id_of(&key("EQ:XNSE:B")), Some(b));
    assert_eq!(master.id_of(&key("EQ:XNSE:C")), None);
}

#[test]
fn a_registered_symbol_resolves_what_its_text_cannot() {
    let mut master = InstrumentMaster::new();
    let apple = master.upsert(Instrument::new(key("EQ:XNAS:AAPL")));
    let tcs = master.upsert(Instrument::new(key("EQ:XNSE:TCS")));
    assert_eq!(master.resolve_symbol("AAPL", None), None);
    master.add_symbol(apple, "AAPL").unwrap();
    assert_eq!(master.resolve_symbol("aapl", None), Some(apple));
    // Without a registration, a symbol that states its venue still resolves.
    assert_eq!(master.resolve_symbol("TCS.NS", None), Some(tcs));
    assert_eq!(master.legacy_symbol(apple).as_deref(), Some("AAPL"));
    assert_eq!(master.legacy_symbol(tcs).as_deref(), Some("TCS.NS"));
    // A symbol means one instrument.
    assert_eq!(
        master.add_symbol(tcs, "AAPL"),
        Err(MasterError::SymbolTaken)
    );
    assert_eq!(master.add_symbol(apple, "AAPL"), Ok(()));
}

#[test]
fn the_kite_list_gives_keys_from_its_columns() {
    let mut master = InstrumentMaster::new();
    let report = master.load_kite_csv(CSV).unwrap();
    assert_eq!((report.added, report.updated), (6, 0));
    let skipped: Vec<(usize, SkipReason)> = report
        .skipped
        .iter()
        .map(|row| (row.line, row.reason))
        .collect();
    assert_eq!(
        skipped,
        [
            (4, SkipReason::Index),
            (8, SkipReason::MissingExpiry),
            (10, SkipReason::UnknownType),
            (11, SkipReason::DuplicateKey),
        ]
    );

    let option = master
        .resolve_kite(KiteExchange::Nfo, "NIFTY26DEC24000CE")
        .unwrap();
    let instrument = master.get(option).unwrap();
    assert_eq!(instrument.key, key("OPT:XNSE:NIFTY:2026-12-29:24000:CE"));
    assert_eq!(instrument.tick_size, Some("0.05".parse::<Px>().unwrap()));
    assert_eq!(instrument.lot_size, Some(Qty::from_int(75)));
    // The list states neither, so neither is filled in.
    assert_eq!(
        (instrument.currency.clone(), instrument.multiplier),
        (None, None)
    );

    // Both directions, and today's symbol for it.
    assert_eq!(
        master.kite_symbol(option),
        Some((KiteExchange::Nfo, "NIFTY26DEC24000CE"))
    );
    assert_eq!(
        master.legacy_symbol(option).as_deref(),
        Some("NFO:NIFTY26DEC24000CE")
    );
    assert_eq!(
        master.resolve_symbol("NFO:NIFTY26DEC24000CE", None),
        Some(option)
    );

    let reliance = master.resolve_symbol("RELIANCE.NS", None).unwrap();
    assert_eq!(
        master.get(reliance).unwrap().name.as_deref(),
        Some("RELIANCE INDUSTRIES, LTD")
    );
    assert_ne!(master.resolve_symbol("RELIANCE.BO", None), Some(reliance));
    // Kite reads a bare symbol as NSE; the master was told so by loading its list.
    assert_eq!(
        master.resolve_kite(KiteExchange::Nse, "RELIANCE"),
        Some(reliance)
    );

    let currency = master
        .resolve_symbol("CDS:USDINR26DEC83.5PE", None)
        .unwrap();
    assert_eq!(
        master.get(currency).unwrap().key,
        InstrumentKey::option(
            Venue::new("XNSE").unwrap(),
            "USDINR",
            "2026-12-29".parse().unwrap(),
            "83.5".parse().unwrap(),
            apex_refdata::OptionRight::Put
        )
        .unwrap()
    );

    let bare = master.resolve_symbol("BARE.NS", None).unwrap();
    let bare = master.get(bare).unwrap();
    assert_eq!(
        (bare.name.clone(), bare.tick_size, bare.lot_size),
        (None, None, None)
    );
}

#[test]
fn reloading_the_list_keeps_ids() {
    let mut master = InstrumentMaster::new();
    master.load_kite_csv(CSV).unwrap();
    let before = master.resolve_symbol("NFO:NIFTY26DECFUT", None).unwrap();
    let report = master.load_kite_csv(CSV).unwrap();
    assert_eq!((report.added, report.updated), (0, 6));
    assert_eq!(
        master.resolve_symbol("NFO:NIFTY26DECFUT", None),
        Some(before)
    );
    assert_eq!(master.len(), 6);
}

#[test]
fn a_file_without_the_needed_columns_is_refused() {
    let mut master = InstrumentMaster::new();
    assert_eq!(
        master.load_kite_csv("a,b\n1,2\n").unwrap_err(),
        MasterError::MissingColumn("tradingsymbol")
    );
    assert!(master.load_kite_csv("").is_err());
    assert!(master.is_empty());
}

#[test]
fn the_kite_list_takes_over_a_symbol_it_gives_to_another_instrument() {
    let mut master = InstrumentMaster::new();
    let other = master.upsert(Instrument::new(key("EQ:XNAS:OTHER")));
    master.add_symbol(other, "RELIANCE.NS").unwrap();
    master.load_kite_csv(CSV).unwrap();
    let reliance = master.resolve_symbol("RELIANCE.NS", None).unwrap();
    assert_ne!(reliance, other);
    assert_eq!(master.legacy_symbol(other).as_deref(), Some("OTHER"));
}
