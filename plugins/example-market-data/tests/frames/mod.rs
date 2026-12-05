//! Synthetic frames in the KiteTicker layout. Not recorded traffic.

#![allow(dead_code)]

fn put(packet: &mut [u8], at: usize, value: u32) {
    packet[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

/// 8 bytes: last price only. Prices are in hundredths.
pub fn ltp(token: u32, last: u32) -> Vec<u8> {
    let mut packet = vec![0; 8];
    put(&mut packet, 0, token);
    put(&mut packet, 4, last);
    packet
}

/// 44 bytes: last price, day volume and day open.
pub fn quote(token: u32, last: u32, volume: u32, open: u32) -> Vec<u8> {
    let mut packet = vec![0; 44];
    put(&mut packet, 0, token);
    put(&mut packet, 4, last);
    put(&mut packet, 16, volume);
    put(&mut packet, 28, open);
    packet
}

/// 184 bytes: a quote with five levels a side, one hundredth apart around the last price.
pub fn full(token: u32, last: u32, volume: u32, open: u32, exchange_seconds: u32) -> Vec<u8> {
    let mut packet = quote(token, last, volume, open);
    packet.resize(184, 0);
    put(&mut packet, 60, exchange_seconds);
    for level in 0..10u32 {
        let at = 64 + level as usize * 12;
        let depth = level % 5 + 1;
        let price = if level < 5 {
            last - depth * 5
        } else {
            last + depth * 5
        };
        put(&mut packet, at, depth * 100);
        put(&mut packet, at + 4, price);
    }
    packet
}

pub fn frame(packets: &[Vec<u8>]) -> Vec<u8> {
    let mut out = (packets.len() as u16).to_be_bytes().to_vec();
    for packet in packets {
        out.extend((packet.len() as u16).to_be_bytes());
        out.extend(packet);
    }
    out
}
