//! The `nano-web-dialog-transfer-v1` writer used by "Continue in Nano Web".
//!
//! The writer itself (the deterministic "stored" ZIP, the importer's name
//! rule, the 20 000-unit message split and the association of files with
//! exported rows) is shared with the headless host and lives in
//! [`piui_runtime::web_dialog_export`]; Nano Desktop adds nothing to it. This
//! module only names what `web_send` uses.

pub(super) use piui_runtime::web_dialog_export::{
    Attachment, BuildError, ExportError, FileOrigin, Message, build, export_messages,
};

#[cfg(test)]
pub(super) use piui_runtime::web_dialog_export::MESSAGE_UNITS;

#[cfg(test)]
pub(super) mod tests {
    //! The independent archive reader the tests of `web_send` use.
    pub(crate) use piui_runtime::web_dialog_export::test_support::{
        binary, importer_accepts, read_zip,
    };
}
