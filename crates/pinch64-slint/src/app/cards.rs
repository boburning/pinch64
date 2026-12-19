// SPDX-License-Identifier: GPL-3.0-or-later

//! A set can fill several slots before an error. Always show the completed
//! port assignments, including an installed card with an uncertain sync.

use pinch64_player::{CardInstall, ImportError};

use crate::{CardReceipt, CardStatus as Status};

pub(super) fn failed(result: CardInstall) -> bool {
    match result {
        CardInstall::Created(result) | CardInstall::Imported(result) => result.is_err(),
        CardInstall::Several(_, result) => result.is_err(),
    }
}

pub(super) fn receipt(result: CardInstall) -> CardReceipt {
    let mut view = CardReceipt {
        failed: failed(result),
        ..Default::default()
    };
    let failure = match result {
        CardInstall::Created(Ok(number)) => {
            view.status = Status::Created;
            view.number = number.into();
            return view;
        }
        CardInstall::Imported(Ok(number)) => {
            view.game_card = usize::from(number) == pinch64_player::PORTS + 1;
            view.status = Status::Copied;
            view.number = number.into();
            return view;
        }
        CardInstall::Created(Err(error)) | CardInstall::Imported(Err(error)) => error,
        CardInstall::Several(cards, result) => {
            [view.first, view.second, view.third, view.fourth] =
                cards.map(|number| i32::from(number.unwrap_or_default()));
            let Err(error) = result else {
                view.status = Status::Several;
                return view;
            };
            error
        }
    };
    view.status = match failure {
        ImportError::Invalid => Status::Invalid,
        ImportError::Cartridge => Status::Cartridge,
        ImportError::Full => Status::Full,
        ImportError::Storage => Status::Storage,
        ImportError::Empty => Status::Empty,
        ImportError::Unconfirmed(number) => {
            view.game_card = usize::from(number) == pinch64_player::PORTS + 1;
            view.number = number.into();
            Status::Unconfirmed
        }
    };
    view
}
