//! `zalor labels`: the conversation labels ("Phân loại"), read-only (`convlabel/get`).
//!
//! Prints each label's id, colour, name and how many conversations it is on; never the
//! conversations themselves. `--json` prints the decrypted answer as is.

use zalo_client::api::chat_actions::{GetLabels, Labels};

use crate::chat::{Ctx, OutputArgs, parse, print_json};
use crate::table::Table;

pub async fn run(ctx: &Ctx, out: &OutputArgs) -> anyhow::Result<()> {
    let raw = ctx.raw(&GetLabels).await?;
    if out.json {
        return print_json(&raw);
    }
    let labels = parse::<Labels>("convlabel/get", raw)?;
    let mut t = Table::new(&["ID", "COLOR", "NAME", "CHATS"]);
    for l in labels.label_data.iter() {
        let name = if l.text.is_empty() {
            l.text_key.as_str()
        } else {
            l.text.as_str()
        };
        t.row(vec![
            l.id.to_string(),
            l.color.clone(),
            name.to_owned(),
            l.conversations.len().to_string(),
        ]);
    }
    print!("{}", t.render());
    println!(
        "{} label(s), version {}",
        labels.label_data.len(),
        labels.version
    );
    Ok(())
}
