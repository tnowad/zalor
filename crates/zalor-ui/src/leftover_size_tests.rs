//! The smaller dialogs and lists under a finger, at every window size
//! ([`fits_a_finger`]). Screens with private parts test themselves.

use zalor_model::{Account, ClientEvent, State, StickerPack, UserId};

use crate::responsive_tests::{fits_a_finger, signed_in_state};

fn with_packs() -> State {
    let mut state = signed_in_state();
    let packs: Vec<_> = (1..4)
        .map(|id| StickerPack {
            id,
            name: "A sticker pack with a rather long name".into(),
            icon_url: None,
            total: 24,
        })
        .collect();
    state.apply(ClientEvent::StickerStoreLoaded(packs.clone()));
    state.apply(ClientEvent::StickerPacksLoaded(packs));
    state
}

#[test]
fn the_sticker_store_fits_a_finger() {
    let state = with_packs();
    let mut store = crate::sticker_store_dialog::StickerStoreDialog::default();
    fits_a_finger("sticker store", |ui| {
        store.show(ui.ctx(), &state);
    });
    store.show_own_packs();
    fits_a_finger("own sticker packs", |ui| {
        store.show(ui.ctx(), &state);
    });
}

#[test]
fn the_attachment_dialogs_fit_a_finger() {
    use crate::attach::dialogs::{BankDialog, ContactPicker, CropDialog};
    use crate::attach::editor::EditorDialog;
    use crate::attach::store::SavedAccount;

    let mut state = signed_in_state();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let mut contacts = ContactPicker::default();
    fits_a_finger("share contact", |ui| {
        contacts.show(ui.ctx(), &state);
    });
    let account = SavedAccount {
        bin: "970436".into(),
        bank_name: "Vietcombank".into(),
        account_number: "0123456789012345678".into(),
        holder: "NGUYEN THI MINH KHAI".into(),
        is_default: false,
    };
    let mut bank = BankDialog::default();
    fits_a_finger("bank account", |ui| {
        bank.show(ui.ctx(), &state, std::slice::from_ref(&account));
    });
    let picture = image::RgbaImage::from_pixel(640, 360, image::Rgba([20, 20, 20, 255]));
    let mut crop = CropDialog::new(picture.clone());
    let mut hide = false;
    fits_a_finger("screenshot", |ui| {
        crop.show(ui.ctx(), &mut hide);
    });
    let mut editor = EditorDialog::new(picture);
    fits_a_finger("photo editor", |ui| {
        editor.show(ui.ctx(), "Done");
    });
}

#[test]
fn the_short_dialogs_fit_a_finger() {
    let state = signed_in_state();
    let recall = crate::multi_actions::Confirm::DeleteForMe(Vec::new());
    fits_a_finger("delete selected", |ui| {
        recall.show(ui.ctx());
    });
    let mut seen = crate::seen_dialog::SeenDialog::new(zalor_model::ConvId::new("g"), 1);
    fits_a_finger("seen by", |ui| {
        seen.show(ui.ctx(), &state);
    });
    fits_a_finger("hidden chats", |ui| {
        crate::hidden_chats::show(ui, &state);
    });
    let mut time = crate::group_tools::time::TimeInput::default();
    fits_a_finger("reminder time", |ui| {
        time.show(ui, "size-test");
    });
}
