//! Background worker that fetches market data so the UI never blocks on the network.
//!
//! The UI sends [`Request`]s and drains [`Update`]s every tick; only the UI thread touches the DB.

mod b3;
mod bcb;
mod yahoo;

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use chrono::{Local, NaiveDate};
use rust_decimal::Decimal;
use ureq::Agent;

use crate::domain::model::{AnnouncedProvento, AssetClass, Quote};
use yahoo::Price;

pub enum Request {
    Quotes(Vec<String>),
    /// (SGS series code, first date to fetch)
    Rates(Vec<(i64, NaiveDate)>),
    /// Declared proventos of each ticker; `true` marks funds (FIIs, Fiagros), which B3 lists
    /// apart from companies.
    Proventos(Vec<(String, bool)>),
    /// Only the listed security type of each ticker (for closed positions, which get no quotes).
    Classify(Vec<String>),
    /// Daily closes for a ticker from `from` through `to`, capped at yesterday.
    History {
        ticker: String,
        from: NaiveDate,
        to: NaiveDate,
    },
}

pub enum Update {
    Quote(Quote),
    QuoteFailed {
        ticker: String,
        error: String,
    },
    /// The proventos a ticker has declared, as B3 lists them now.
    Proventos {
        ticker: String,
        events: Vec<AnnouncedProvento>,
    },
    ProventosFailed {
        ticker: String,
        error: String,
    },
    ProventosDone,
    /// The security type B3 lists for a ticker.
    Classified {
        ticker: String,
        class: AssetClass,
    },
    QuotesDone {
        ok: usize,
        failed: usize,
    },
    Rates {
        series: i64,
        points: Vec<(NaiveDate, Decimal)>,
    },
    RatesFailed {
        series: i64,
        error: String,
    },
    RatesDone,
    History {
        ticker: String,
        points: Vec<(NaiveDate, Decimal)>,
    },
    HistoryFailed {
        ticker: String,
        error: String,
    },
}

pub struct Market {
    requests: Sender<Request>,
    pub updates: Receiver<Update>,
}

impl Market {
    pub fn spawn() -> Market {
        let (req_tx, req_rx) = mpsc::channel::<Request>();
        let (upd_tx, upd_rx) = mpsc::channel::<Update>();
        thread::Builder::new()
            .name("market".into())
            .spawn(move || worker(req_rx, upd_tx))
            .expect("spawn market thread");
        Market {
            requests: req_tx,
            updates: upd_rx,
        }
    }

    /// A market with no worker: tests read its requests and send its updates.
    #[cfg(test)]
    pub fn fake() -> (Market, Sender<Update>, Receiver<Request>) {
        let (req_tx, req_rx) = mpsc::channel::<Request>();
        let (upd_tx, upd_rx) = mpsc::channel::<Update>();
        let market = Market {
            requests: req_tx,
            updates: upd_rx,
        };
        (market, upd_tx, req_rx)
    }

    pub fn request(&self, r: Request) {
        // The worker only stops when this sender is dropped, so send cannot fail while we exist.
        let _ = self.requests.send(r);
    }
}

fn worker(requests: Receiver<Request>, updates: Sender<Update>) {
    let agent: Agent = Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .into();

    for req in requests {
        let sent = match req {
            Request::Quotes(tickers) => {
                let (mut ok, mut failed) = (0, 0);
                for ticker in tickers {
                    let update = match yahoo::fetch(&agent, &ticker) {
                        Ok(p) => {
                            ok += 1;
                            if let Some(class) = p.class {
                                let ticker = ticker.clone();
                                if updates.send(Update::Classified { ticker, class }).is_err() {
                                    return;
                                }
                            }
                            Update::Quote(Quote {
                                ticker,
                                price: p.price,
                                prev_close: p.prev_close,
                                fetched_at: Local::now().naive_local(),
                            })
                        }
                        Err(e) => {
                            failed += 1;
                            Update::QuoteFailed {
                                ticker,
                                error: format!("{e:#}"),
                            }
                        }
                    };
                    if updates.send(update).is_err() {
                        return;
                    }
                }
                updates.send(Update::QuotesDone { ok, failed })
            }
            Request::Proventos(tickers) => {
                for (ticker, fund) in tickers {
                    let update = match b3::fetch(&agent, &ticker, fund) {
                        Ok(events) => Update::Proventos { ticker, events },
                        Err(e) => Update::ProventosFailed {
                            ticker,
                            error: format!("{e:#}"),
                        },
                    };
                    if updates.send(update).is_err() {
                        return;
                    }
                }
                updates.send(Update::ProventosDone)
            }
            Request::Classify(tickers) => {
                // Best effort and silent: delisted tickers simply stay as they are.
                for ticker in tickers {
                    if let Ok(Price {
                        class: Some(class), ..
                    }) = yahoo::fetch(&agent, &ticker)
                        && updates.send(Update::Classified { ticker, class }).is_err()
                    {
                        return;
                    }
                }
                Ok(())
            }
            Request::Rates(wanted) => {
                let today = Local::now().date_naive();
                for (series, from) in wanted {
                    let update = match bcb::fetch(&agent, series, from, today) {
                        Ok(points) => Update::Rates { series, points },
                        Err(e) => Update::RatesFailed {
                            series,
                            error: format!("{e:#}"),
                        },
                    };
                    if updates.send(update).is_err() {
                        return;
                    }
                }
                updates.send(Update::RatesDone)
            }
            Request::History { ticker, from, to } => {
                // Today's bar is still moving; the live quote covers today.
                let yesterday = Local::now().date_naive() - chrono::Days::new(1);
                updates.send(
                    match yahoo::fetch_history(&agent, &ticker, from, to.min(yesterday)) {
                        Ok(points) => Update::History { ticker, points },
                        Err(e) => Update::HistoryFailed {
                            ticker,
                            error: format!("{e:#}"),
                        },
                    },
                )
            }
        };
        if sent.is_err() {
            return;
        }
    }
}
