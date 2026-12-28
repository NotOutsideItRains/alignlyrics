//! Word timing for line-synced lyrics.
//!
//! The pronunciation lookup, phone sequence and decoder are ported from Composer
//! (https://github.com/better-lyrics/composer, AGPL-3.0).
pub mod accounts;
pub mod aimade;
pub mod align;
pub mod audio;
pub mod automix;
pub mod compare;
pub mod gpu;
pub mod ctc;
pub mod decoder;
pub mod legal;
pub mod erase;
pub mod lexicon;
#[macro_use]
pub mod log;
pub mod lrc;
pub mod numbers;
pub mod pipeline;
pub mod roformer;
pub mod romanian;
pub mod separate;
pub mod server;
pub mod deepl;
pub mod details;
pub mod discord;
pub mod ttml;
pub mod translate;
pub mod video;
pub mod youtube;
pub mod library;
pub mod links;
pub mod lyrics;
pub mod api;
pub mod clip;
pub mod exports;
pub mod family;
pub mod feed;
pub mod helper;
pub mod stage;
pub mod motion;
pub mod player;
pub mod public;
pub mod social;
pub mod work;
pub mod sources;
