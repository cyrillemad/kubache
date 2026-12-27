/// The hook points. Each does nothing in Sunrise.
#[cfg(feature = "client")]
impl crate::game::ClientGame<'_> {
    /// Once a client tick, after the window's tick ran (`ClientTickEvent.Post`).
    pub fn native_client_tick_post(&mut self) {
        if let Some(remote) = self.client.remote.as_mut() {
            remote
                .rider_views
                .begin(self.client.settings.extras.stabilize_contraptions);
        }
        self.fire_client_tick_post();
    }
}
