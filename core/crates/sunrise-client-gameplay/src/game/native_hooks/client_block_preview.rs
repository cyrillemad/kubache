#[cfg(feature = "client")]
impl crate::game::ClientGame<'_> {
    pub(in crate::game) fn native_client_block_preview(
        &self,
        call: mod_api::__private::ClientBlockPreviewCall<'_>,
    ) {
        self.fire_client_block_preview(call);
    }
}
