//! One owner, one in-flight mutation, mandatory independent readback.
use super::{Error, PAGE, SECTOR};
use core::{
    fmt,
    ops::Range,
    task::{Poll, ready},
};

/// An erase or single-page program request. Copy the borrowed input before
/// returning. The only permitted erase unit is 4096 bytes, program page 256.
#[derive(Clone, Copy)]
pub enum Mutation<'a> {
    /// One sector starting at the submitted address.
    Erase,
    /// One nonempty page fragment. Never crosses a page boundary.
    Program(&'a [u8]),
}

impl fmt::Debug for Mutation<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Erase => f.write_str("Erase"),
            Self::Program(b) => f.debug_tuple("Program").field(&b.len()).finish(),
        }
    }
}

/// Explicitly distinguish failure before issue from ambiguous completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// Guaranteed not issued, or a failed read with no operation pending.
    Refused,
    /// A command might still be active, or its result is unknown.
    Uncertain,
}

/// Exclusive, nonblocking NOR port. No callbacks may borrow a caller's
/// buffers after a method returns. Each operation must be bounded. The port
/// owns DMA, cache coherence, protection checks and physical time limits.
/// Drain all prior generations before handing the port to a new storage owner.
/// It must preserve any uncertainty across transport and receiver resets.
/// Never implement a write by blocking until WIP clears.
pub trait Backend {
    /// Pure preflight of a whole absolute range, including geometry, capacity,
    /// exclusions, aliases and the current write grant. Recheck during submit.
    fn permits(&self, range: Range<u32>) -> bool;
    /// Read at most one page. Pending means unissued. Pending, Ready and
    /// Refused must leave no outstanding read, buffer use or late completion,
    /// even if the receiver is dropped before the next poll.
    /// # Errors
    /// Report Uncertain unless physical quiescence is known. Never return stale data.
    fn read(&mut self, address: u32, out: &mut [u8]) -> Result<Poll<()>, Fault>;
    /// Pending guarantees nothing was issued. Ready accepts exactly once.
    /// # Errors
    /// Use [`Fault::Uncertain`] if issue cannot be ruled out.
    fn submit(&mut self, ticket: u32, address: u32, cmd: Mutation<'_>) -> Result<Poll<()>, Fault>;
    /// Pending means busy. Ready returns a nonzero ticket after that command
    /// retired and caches were refreshed. A duplicate from an earlier ticket
    /// must never consume the current request. Filter notifications from
    /// previous owners at the port before exposing any completion here.
    /// # Errors
    /// Any error after acceptance isolates the owner.
    fn complete(&mut self) -> Result<Poll<u32>, Fault>;
}

/// Medium operation that needs independent reconciliation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// A standalone journal or candidate read did not establish quiescence.
    Read,
    /// A whole sector was submitted for erasure.
    Erase,
    /// A page or fragment was submitted for programming.
    Program,
}

/// First affected span. A read fault during write verification retains the
/// entire original write span, not just the page being compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Suspect {
    /// The request whose outcome could not be established.
    pub operation: Operation,
    /// Absolute byte address.
    pub address: u32,
    /// Length in bytes.
    pub bytes: u32,
    /// First failure, including cancellation, timeout or lost completion.
    pub cause: Error,
}

#[derive(Debug)]
struct Flight {
    span: Suspect,
    checked: u32,
    busy: bool,
}

impl Flight {
    fn new(operation: Operation, address: u32, bytes: u32) -> Self {
        Self {
            span: Suspect {
                operation,
                address,
                bytes,
                cause: Error::Uncertain,
            },
            checked: 0,
            busy: true,
        }
    }
}

/// A retained medium owner. Dropping a receiver never resets a pending ticket.
/// Keep the same owner across receiver reconstruction. After a physical reset
/// the board must separately prove quiescence and rule out uncertain writes
/// before supplying a port. A journal cannot prove that an in-flight erase ended.
pub struct Storage<B> {
    port: B,
    ticket: u32,
    flight: Option<Flight>,
}

impl<B> fmt::Debug for Storage<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Storage")
            .field("flight", &self.flight)
            .finish_non_exhaustive()
    }
}

impl<B> Storage<B> {
    /// Take ownership of a known idle, reconciled medium.
    #[must_use]
    pub const fn new(port: B) -> Self {
        Self {
            port,
            ticket: 0,
            flight: None,
        }
    }

    /// Retained command evidence. A nonempty result forbids another receiver.
    #[must_use]
    pub fn suspect(&self) -> Option<Suspect> {
        self.flight.as_ref().map(|f| f.span)
    }

    pub(super) fn backend(&self) -> &B {
        &self.port
    }

    pub(super) fn isolate(&mut self, cause: Error) {
        if let Some(f) = self.flight.as_mut() {
            f.span.cause = cause;
        }
    }
}

fn fault(f: Fault) -> Error {
    match f {
        Fault::Refused => Error::Media,
        Fault::Uncertain => Error::Uncertain,
    }
}

impl<B: Backend> Storage<B> {
    pub(super) fn read(&mut self, address: u32, out: &mut [u8]) -> Poll<Result<(), Error>> {
        let bytes = u32::try_from(out.len()).map_err(|_| Error::Layout)?;
        let result = self.port.read(address, out);
        if matches!(result, Err(Fault::Uncertain)) {
            self.flight = Some(Flight::new(Operation::Read, address, bytes));
        }
        result.map_err(fault)?.map(Ok)
    }

    /// Poll repeatedly with the same immutable command until Ready. No call
    /// consumes more than one submission, completion or verification read.
    pub(super) fn write(&mut self, address: u32, cmd: Mutation<'_>) -> Poll<Result<(), Error>> {
        let (operation, bytes) = match cmd {
            Mutation::Erase => (Operation::Erase, SECTOR),
            Mutation::Program(data) => (
                Operation::Program,
                u32::try_from(data.len()).map_err(|_| Error::Layout)?,
            ),
        };
        let Some(f) = self.flight.as_mut() else {
            let next = self.ticket.checked_add(1).ok_or(Error::Order)?;
            let issued = self.port.submit(next, address, cmd);
            match issued {
                Ok(Poll::Pending) => return Poll::Pending,
                Err(Fault::Refused) => return Poll::Ready(Err(Error::Media)),
                Ok(Poll::Ready(())) | Err(Fault::Uncertain) => {}
            }
            self.ticket = next;
            self.flight = Some(Flight::new(operation, address, bytes));
            if let Err(e) = issued {
                return Poll::Ready(Err(fault(e)));
            }
            return Poll::Pending;
        };
        if f.span.operation != operation || f.span.address != address || f.span.bytes != bytes {
            return Poll::Ready(Err(Error::Uncertain));
        }
        if f.busy {
            let completed = ready!(self.port.complete().map_err(fault)?);
            // Tickets increase without wrapping over the owner's lifetime.
            // Consume one old duplicate per step, still subject to both deadlines.
            if (1..self.ticket).contains(&completed) {
                return Poll::Pending;
            }
            if completed != self.ticket {
                return Poll::Ready(Err(Error::Stale));
            }
            f.busy = false;
            return Poll::Pending;
        }
        let mut page = [0; PAGE as usize];
        let next = (bytes - f.checked).min(PAGE);
        let read = &mut page[..next as usize];
        ready!(self.port.read(address + f.checked, read).map_err(fault)?);
        let ok = match cmd {
            Mutation::Erase => read.iter().all(|&b| b == 0xff),
            Mutation::Program(data) => read == data,
        };
        if !ok {
            return Poll::Ready(Err(Error::Verify));
        }
        f.checked += next;
        if f.checked != bytes {
            return Poll::Pending;
        }
        self.flight = None;
        Poll::Ready(Ok(()))
    }
}
