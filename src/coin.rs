//! The coin a symbol trades, for the bot's blacklist: one entry covers every
//! pair of the coin, and the bot and the Lab read a symbol the same way.

/// Longest first: `FDUSD` before `USD`.
const QUOTES: &[&str] = &["FDUSD", "USDT", "USDC", "BUSD", "TUSD", "USD"];
/// Coins that end like a quote, when they stand alone.
const STABLES: &[&str] = &["FDUSD", "BUSD", "TUSD", "PYUSD", "RLUSD", "GUSD", "AUSD", "SUSD", "BFUSD", "XUSD", "LUSD", "CRVUSD"];
/// What may follow the coin after a separator: `PEPE-USDT-SWAP`, `ETH-BTC`.
const AFTER: &[&str] = &["FDUSD", "USDT", "USDC", "BUSD", "TUSD", "USD", "PERP", "SWAP", "BTC", "ETH", "EUR"];
/// Venues list cheap coins by the thousand: `1000PEPEUSDT`, `1MBABYDOGEUSDT`.
const LOTS: &[&str] = &["1000", "1000000", "1M", "10000"];

/// The names a venue may list `coin` under in lots. A lot is not always the
/// same coin (Binance futures have both `CAT` and `1000CAT`), so a caller
/// tries these only when the venue does not list the coin itself.
pub fn lots_of(coin: &str) -> Vec<String> {
    LOTS.iter().map(|l| format!("{l}{coin}")).chain([format!("{coin}1000"), format!("K{coin}")]).collect()
}

/// The coin of a venue's pair. `name` is the venue's own (`PairInfo::
/// display_name`, "ETH/BTC"), or the symbol where there is none; unlike
/// [`coin_of`] it is known to be a pair, so any quote may follow a separator.
pub fn pair_coin(name: &str) -> Option<String> {
    let base = name.split_once(['/', '-']).map(|(b, _)| b).filter(|b| !b.is_empty() && b.chars().all(char::is_alphanumeric));
    if let Some(base) = base {
        return Some(base.to_uppercase());
    }
    coin_of(name).or_else(|| {
        let base = name.split(['-', '_', ':']).next().filter(|b| !b.is_empty() && b.chars().all(char::is_alphanumeric))?;
        Some(base.to_uppercase())
    })
}

/// The coin of a symbol, or of what a user typed for one, in upper case:
/// `PEPE`, `pepe`, `$PEPE`, `PEPEUSDC`, `PEPE-USDT-SWAP`, `PEPEUSD_PERP` →
/// `PEPE`. `1000PEPE` stays `1000PEPE` ([`lots_of`]). `None` when the text cannot be a coin; a bot's
/// name (`shot-alts`) is none.
pub fn coin_of(text: &str) -> Option<String> {
    let text = text.trim().trim_start_matches('$').to_uppercase();
    let mut parts = text.split(['-', '_', '/', ':']);
    let base = parts.next().unwrap_or_default();
    if base.is_empty() || !base.chars().all(char::is_alphanumeric) {
        return None;
    }
    if STABLES.contains(&base) {
        return Some(base.to_string());
    }
    let cut = QUOTES.iter().find_map(|q| base.strip_suffix(q).filter(|b| !b.is_empty()));
    if cut.is_none() && parts.next().is_some_and(|next| !AFTER.contains(&next)) {
        return None;
    }
    Some(cut.unwrap_or(base).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_form_of_a_pair_is_one_coin() {
        for s in [
            "PEPE", "pepe", " $pepe ", "PEPEUSDT", "pepeusdc", "PEPEFDUSD", "PEPE-USDT-SWAP", "PEPE_USDT", "PEPEUSD_PERP", "PEPEUSDT_260925", "PEPE/USDT", "PEPE-PERP",
        ] {
            assert_eq!(coin_of(s).as_deref(), Some("PEPE"), "{s}");
        }
    }

    #[test]
    fn a_coin_is_not_cut_short() {
        for (s, coin) in [
            ("1INCHUSDT", "1INCH"),
            ("1MBABYDOGEUSDT", "1MBABYDOGE"),
            ("1000PEPEUSDT", "1000PEPE"),
            ("USDCUSDT", "USDC"),
            ("USDT", "USDT"),
            ("FDUSDUSDT", "FDUSD"),
            ("busd", "BUSD"),
            ("XUSD-USDT", "XUSD"),
            ("BUSDT", "B"),
            ("KAVAUSDT", "KAVA"),
            ("kavausdt", "KAVA"),
            ("ETHBTC", "ETHBTC"),
            ("币安人生USDT", "币安人生"),
        ] {
            assert_eq!(coin_of(s).as_deref(), Some(coin), "{s}");
            assert_eq!(coin_of(coin).as_deref(), Some(coin), "{coin} again");
        }
    }

    #[test]
    fn a_pair_of_the_venue_has_a_coin_whatever_its_quote() {
        for (name, coin) in [
            ("ETH/BTC", "ETH"), ("PEPE/EUR", "PEPE"), ("XUSD/USDT", "XUSD"), ("kPEPE/USDC", "KPEPE"),
            ("BTC-TRY", "BTC"), ("XUSDX-USDT", "XUSDX"), ("AUSDUSD-USDT", "AUSDUSD"), ("BTC-USDG", "BTC"), ("BTC-USDT-SWAP", "BTC"), ("BTCUSDT", "BTC"),
        ] {
            assert_eq!(pair_coin(name).as_deref(), Some(coin), "{name}");
        }
        assert_eq!((pair_coin(""), pair_coin("/")), (None, None));
    }

    #[test]
    fn the_lots_of_a_coin() {
        let lots = lots_of("PEPE");
        for name in ["1000PEPEUSDT", "PEPE1000USDT", "kPEPE"] {
            assert!(lots.contains(&coin_of(name).unwrap()), "{name}");
        }
    }

    #[test]
    fn what_cannot_be_a_coin_is_refused() {
        for s in ["", "  ", "$", "#bnum", "PE PE", "*", "shot-alts", "my_bot"] {
            assert_eq!(coin_of(s), None, "{s:?}");
        }
    }
}
