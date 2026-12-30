use super::Ports;
use hw_model_pipeline::{Stage, StagePorts, StepOutcome};
use hw_model_qemu_pcie::{DmaFault, DmaRead, Fault};
use transaction_model::{
    Error,
    pattern::{expected_word, guest_word_address},
    protocol::{Reply, Request},
};

#[derive(Default)]
enum Transfer {
    #[default]
    Idle,
    Offered(DmaRead),
    Waiting(DmaRead),
    Returned,
}

/// The single-flight X target retains the request; this port owns its external transfer.
#[derive(Default)]
pub(super) struct DmaPort {
    transfer: Transfer,
    sequence: u64,
}

impl DmaPort {
    fn issue(&mut self, tag: u64) -> Result<(), Error> {
        if !matches!(self.transfer, Transfer::Idle) {
            return Err(Error::Internal);
        }
        self.sequence = self.sequence.checked_add(1).ok_or(Error::Internal)?;
        self.transfer = Transfer::Offered(DmaRead {
            token: self.sequence,
            address: guest_word_address(tag),
            size: 8,
        });
        Ok(())
    }
    pub(super) const fn publish(&mut self) -> Option<DmaRead> {
        let Transfer::Offered(read) = self.transfer else {
            return None;
        };
        self.transfer = Transfer::Waiting(read);
        Some(read)
    }
    pub(super) fn finish(
        &mut self,
        token: u64,
        result: Result<u64, DmaFault>,
    ) -> Result<(), Fault> {
        let Transfer::Waiting(read) = self.transfer else {
            return Err(Fault::Rejected);
        };
        if token != read.token {
            return Err(Fault::Rejected);
        }
        if result != Ok(expected_word(read.address)) {
            return Err(Fault::Fatal);
        }
        self.transfer = Transfer::Returned;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct DmaService(Option<Request>);
impl StagePorts for DmaService {
    type Input = Request;
    type Output = Reply;
    type Error = Error;
}

impl Stage<Ports> for DmaService {
    fn step(
        &mut self,
        ports: &mut Ports,
        input: &mut Option<Request>,
    ) -> StepOutcome<Reply, Error> {
        let port = &mut ports.dma;
        if self.0.is_none()
            && let Some(request) = input.take()
        {
            if let Err(e) = port.issue(request.tag()) {
                return StepOutcome::Complete(Err(e));
            }
            self.0 = Some(request);
        }
        if matches!(port.transfer, Transfer::Returned) {
            port.transfer = Transfer::Idle;
            StepOutcome::Complete(
                self.0
                    .take()
                    .map(Request::into_reply)
                    .ok_or(Error::Internal),
            )
        } else {
            StepOutcome::InProgress
        }
    }
}
