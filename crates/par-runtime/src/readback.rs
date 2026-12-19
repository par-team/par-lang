pub use crate::data::Data;
pub use crate::primitive::Number;

use crate::external::{Output, PrimitiveType};
use crate::primitive::ParString;
use arcstr::ArcStr;
use bytes::Bytes;
use num_bigint::{BigInt, BigUint};

use std::future::Future;

pub struct Handle {
    pub handle: super::flat::readback::Handle,
}

impl From<super::flat::readback::Handle> for Handle {
    fn from(value: super::flat::readback::Handle) -> Self {
        Self { handle: value }
    }
}

impl Handle {
    /// Disposes of a value satisfying the `drop` constraint, running its cleanup branches.
    pub fn close(self) {
        self.handle.close()
    }

    pub fn break_(self) {
        self.handle.break_()
    }

    pub fn continue_(self) {
        self.handle.continue_()
    }

    pub async fn case(&mut self) -> ArcStr {
        self.handle.case().await
    }

    pub fn signal(&mut self, s: ArcStr) {
        self.handle.signal(s)
    }

    pub fn signal_break(self, s: ArcStr) {
        self.handle.signal_break(s)
    }

    pub fn send(&mut self) -> Handle {
        Handle::from(self.handle.send())
    }

    pub fn receive(&mut self) -> Handle {
        Handle::from(self.handle.receive())
    }

    pub async fn receive_number(&mut self) -> Number {
        self.handle.receive_number().await.unwrap()
    }

    pub async fn receive_data(&mut self) -> Data {
        self.handle.receive_data().await.unwrap()
    }

    pub fn duplicate(&mut self) -> Handle {
        Handle::from(self.handle.duplicate())
    }

    /// Provides the value, and ends the session.
    pub fn provide(self, value: impl Output) {
        self.handle.provide(value)
    }

    pub fn provide_int(self, value: BigInt) {
        self.provide(value)
    }

    pub fn provide_nat(self, value: BigUint) {
        self.provide(value)
    }

    pub fn provide_float(self, value: f64) {
        self.provide(value)
    }

    pub fn provide_string(self, value: ParString) {
        self.provide(value)
    }

    pub fn provide_bytes(self, value: Bytes) {
        self.provide(value)
    }

    pub fn provide_char(self, value: char) {
        self.provide(value)
    }

    pub fn provide_byte(self, value: u8) {
        self.provide(value)
    }

    pub fn send_number(&mut self, value: &Number) {
        self.handle.send_number(value)
    }

    pub fn provide_number(self, value: &Number) {
        self.handle.provide_number(value)
    }

    pub fn send_data(&mut self, value: &Data) {
        self.handle.send_data(value)
    }

    pub fn provide_data(self, value: &Data) {
        self.handle.provide_data(value)
    }

    /// Waits for a primitive value of type `T`.
    pub async fn primitive<T: PrimitiveType>(self) -> T {
        T::from_primitive(self.handle.primitive().await.unwrap())
    }

    pub async fn byte(self) -> u8 {
        self.primitive().await
    }

    pub async fn char(self) -> char {
        self.primitive().await
    }

    pub async fn string(self) -> ParString {
        self.primitive().await
    }

    pub async fn bytes(self) -> Bytes {
        self.primitive().await
    }

    pub async fn int(self) -> BigInt {
        self.primitive().await
    }

    pub async fn float(self) -> f64 {
        self.primitive().await
    }

    pub async fn nat(self) -> BigUint {
        self.primitive().await
    }

    pub async fn number(self) -> Number {
        self.primitive().await
    }

    pub async fn data(self) -> Data {
        self.handle.data().await.unwrap()
    }

    pub fn link(self, dual: Handle) {
        self.handle.link_with(dual.handle)
    }

    pub fn concurrently<F>(self, f: impl FnOnce(Self) -> F)
    where
        F: 'static + Send + Future<Output = ()>,
    {
        self.handle.concurrently(move |handle| f(Handle { handle }))
    }

    pub fn provide_box<Fun, Fut>(self, f: Fun)
    where
        Fun: 'static + Send + Sync + Fn(Handle) -> Fut,
        Fut: 'static + Send + Future<Output = ()>,
    {
        self.handle
            .provide_external_closure(move |handle| f(Handle { handle }))
    }
}
