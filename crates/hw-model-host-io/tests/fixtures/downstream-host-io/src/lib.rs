//! Connect a one-request service to a one-byte pipe using registry crates.
#[cfg(test)]
mod tests {
    use hw_model_host_io::{Port, Service, framed};
    use std::io;
    use tokio::io::duplex;

    struct Echo;

    impl Service<u32> for Echo {
        type Response = u32;
        async fn call(&mut self, word: u32) -> io::Result<u32> {
            Ok(word)
        }
    }

    #[tokio::test]
    async fn accepted_words_cross_the_link_once() -> io::Result<()> {
        let mut service = Port::spawn(Echo);
        let (left, right) = duplex(1);
        let decode = |bytes: &[u8; 4]| Ok(u32::from_le_bytes(*bytes));
        let (_, mut tx) = framed(left, u32::to_le_bytes, decode);
        let (mut rx, _) = framed(right, u32::to_le_bytes, decode);
        let mut words = [3, 7].into_iter();
        for expected in [3, 7] {
            service.submit(|| words.next())?;
            service.submit(|| words.next())?;
            let word = service.recv().await?;
            assert!(tx.submit(|| Some(word)));
            assert!(!tx.submit(|| words.next()));
            let ((), received) = tokio::try_join!(tx.flush(), rx.recv())?;
            assert_eq!(received, Some(expected));
        }
        Ok(())
    }
}
