//! Numeric events from a scripted streaming client.
use ledgerbook::prompt::{reconcile, Basis, Error, Status, Step, Stream, Tokens};

fn step(id: usize, reused: Option<u64>) -> Step {
    let tokens = Tokens::new(Basis::Supplied, Some(10), reused, Some(4), Some(1)).unwrap();
    Stream::new(id, 20)
        .finish(40, Status::Finished, tokens)
        .unwrap()
}

#[test]
fn observe_stream() {
    let mut observer = Stream::new(0, 100);
    observer.chunk(101, 0).unwrap();
    observer.chunk(102, "thought".len()).unwrap();
    observer.chunk(105, "answer".len()).unwrap();
    let tokens = Tokens::new(Basis::Evaluated, Some(3), Some(7), Some(4), Some(1)).unwrap();
    let row = observer.finish(110, Status::Cancelled, tokens).unwrap();
    assert_eq!(row.tokens, step(0, Some(7)).tokens);
    assert_eq!(row.first_output, Some(2));
    assert_eq!(row.elapsed, 10);
    let empty = Stream::new(1, 0)
        .finish(0, Status::Finished, Tokens::default())
        .unwrap();
    assert_eq!(empty.first_output, None);
    let mut immediate = Stream::new(2, 0);
    immediate.chunk(0, 1).unwrap();
    assert_eq!(
        immediate
            .finish(0, Status::Failed, Tokens::default())
            .unwrap()
            .first_output,
        Some(0)
    );
    let audit = reconcile(2, &[row, empty], &[], Tokens::default()).unwrap();
    assert_eq!(audit.interrupted, 1);
    assert_eq!(audit.full_rereads, None);
    assert_eq!(Stream::new(0, 9).chunk(8, 1), Err(Error::Clock));
    assert_eq!(
        Tokens::new(Basis::Supplied, Some(1), Some(2), None, None),
        Err(Error::Count)
    );
    assert_eq!(
        Tokens::new(Basis::Evaluated, Some(u64::MAX), Some(1), None, None),
        Err(Error::Count)
    );
}

#[test]
fn reconcile_steps() {
    let first = step(0, Some(0));
    let second = step(1, Some(7));
    let last = Step {
        status: Status::Cancelled,
        ..step(2, Some(0))
    };
    let totals = Tokens::new(Basis::Supplied, Some(30), Some(7), Some(12), Some(3)).unwrap();
    let audit = reconcile(3, &[second, first, last], &[1, 1], totals).unwrap();
    assert_eq!(audit.totals, totals);
    assert_eq!(audit.totals.evaluated, Some(23));
    assert_eq!(audit.full_rereads, Some(1));
    assert_eq!(audit.interrupted, 1);
    let gap = reconcile(3, &[first, last], &[], totals).unwrap();
    assert_eq!((gap.missing, gap.first_missing), (1, Some(1)));
    assert_eq!(gap.totals, Tokens::default());
    assert_eq!(gap.full_rereads, None);
    assert_eq!(
        reconcile(3, &[first, last], &[1], totals),
        Err(Error::Identity)
    );
    assert_eq!(
        reconcile(3, &[first, first], &[], totals),
        Err(Error::Identity)
    );
    assert_eq!(
        reconcile(2, &[first, last], &[], totals),
        Err(Error::Identity)
    );
    assert_eq!(
        reconcile(2, &[first, second], &[], totals),
        Err(Error::Mismatch)
    );
    let unknown = step(1, None);
    let audit = reconcile(3, &[first, unknown, last], &[], totals).unwrap();
    assert_eq!(audit.totals.reused, None);
    assert_eq!(audit.totals.evaluated, None);
    assert_eq!(audit.totals.supplied, Some(30));
    assert_eq!(audit.full_rereads, None);
}
