//! A resolution that adjusts itself: when a running game does not get to 60 frames per second (or to
//! the limit that the player chose, if it is lower) and it is the graphics card that takes long, the
//! 3D picture is drawn with a little fewer pixels; when there is time to spare, with more again. The
//! menus and the HUD always have all of theirs. Only for who leaves the resolution to the engine.

/// How much smaller each step makes the picture, from side to side; and how many steps there are.
const STEP: f32 = 0.92;
const STEPS: u32 = 6;
/// The frames that a decision looks at: for so many seconds, and at least so many.
const WINDOW: f32 = 0.75;
const FEW: usize = 20;
/// Seconds with time to spare before a step up, at first and at most: each time that a step up has
/// to be taken back soon, twice as many.
const PATIENCE: [f32; 2] = [3.0, 60.0];
/// Seconds without trying again when fewer pixels did not help, at first and at most: twice as many
/// each time.
const REST: [f32; 2] = [30.0, 480.0];

#[derive(Default)]
pub struct Pace {
    /// Steps down from the whole picture.
    steps: u32,
    /// Of the frames of this window, in ms: how long each one took, and the card for all of them.
    took: Vec<f32>,
    card: f32,
    /// Seconds with time to spare so far, and since the last step up.
    easy: f32,
    raised: Option<f32>,
    patience: f32,
    /// While it goes down: how many steps there were before, and how long a frame took then, all of it
    /// and the card.
    falling: Option<(u32, f32, f32)>,
    /// Seconds of rest that are left, and how many there were the last time.
    rest: f32,
    rested: f32,
}

impl Pace {
    /// By how much to make the picture smaller.
    pub fn scale(&self) -> f32 {
        STEP.powi(self.steps as i32)
    }

    /// A frame is over. In ms: how long it took, how long the card worked on it (0: nobody knows),
    /// and how long it should take.
    pub fn frame(&mut self, took: f32, card: f32, goal: f32) {
        // (a window that is hidden, or a computer that slept)
        if took > 500.0 {
            (self.took, self.card) = (vec![], 0.0);
            return;
        }
        self.took.push(took);
        self.card += card;
        let seconds = self.took.iter().sum::<f32>() / 1000.0;
        if seconds < WINDOW || self.took.len() < FEW {
            return;
        }
        let mut all = std::mem::take(&mut self.took);
        let card = std::mem::take(&mut self.card) / all.len() as f32;
        // a frame now and then that takes much longer (something arrives from the disk) says nothing
        // about the others
        all.sort_by(f32::total_cmp);
        all.truncate(all.len() - all.len().div_ceil(10));
        let took = all.iter().sum::<f32>() / all.len() as f32;
        self.decide(took, card, goal, seconds);
    }

    fn decide(&mut self, took: f32, card: f32, goal: f32, seconds: f32) {
        self.raised = self.raised.map(|since| since + seconds).filter(|since| *since < 6.0);
        self.rest = (self.rest - seconds).max(0.0);
        let late = took > goal * 1.04;
        // with fewer pixels only the card has less to do
        if late && card > took * 0.55 {
            self.easy = 0.0;
            if self.raised.take().is_some() {
                // that step up was too much
                self.patience = (self.patience.max(PATIENCE[0]) * 2.0).min(PATIENCE[1]);
                self.steps += 1;
                return;
            }
            if self.rest > 0.0 {
                return;
            }
            let (from, all, of_card) = *self.falling.get_or_insert((self.steps, took, card));
            if card < goal * 0.75 && all - took < (of_card - card) * 0.5 {
                // the card has time to spare, and what it saved did not make the frames shorter: it is
                // a screen that shows fewer pictures per second, or another program
                self.rested = (self.rested * 2.0).clamp(REST[0], REST[1]);
                (self.steps, self.falling, self.rest) = (from, None, self.rested);
            } else if self.steps < STEPS {
                self.steps = (self.steps + if took > goal * 1.4 { 2 } else { 1 }).min(STEPS);
            }
            return;
        }
        self.falling = None;
        // one step more must leave some time to spare
        if !late && self.steps > 0 && card > 0.0 && card / (STEP * STEP) < goal * 0.8 {
            self.easy += seconds;
            if self.easy >= self.patience.max(PATIENCE[0]) {
                self.steps -= 1;
                (self.easy, self.raised) = (0.0, Some(0.0));
            }
        } else {
            self.easy = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOAL: f32 = 1000.0 / 60.0;

    /// A computer: the ms that its card takes for what does not depend on the pixels and for all of
    /// them, the ones that its processor takes, and the ones between two pictures of its screen.
    #[derive(Clone, Copy)]
    struct Computer {
        rest: f32,
        pixels: f32,
        processor: f32,
        screen: f32,
    }

    impl Computer {
        /// Runs for some seconds; how long a frame took in the last three, and how many times the
        /// resolution changed.
        fn run(&self, pace: &mut Pace, seconds: f32) -> (f32, u32) {
            let (mut time, mut last, mut changes) = (0.0, vec![], 0);
            while time < seconds {
                let card = self.rest + self.pixels * pace.scale().powi(2);
                let work = card.max(self.processor);
                // (some frames take a little longer than others, and it is shown when the screen is ready)
                let work = work * (1.0 + (last.len() % 5) as f32 * 0.01);
                let took = (work / self.screen).ceil() * self.screen;
                let before = pace.steps;
                pace.frame(took, card, GOAL);
                changes += (pace.steps != before) as u32;
                time += took / 1000.0;
                last.push((time, took));
            }
            last.retain(|(at, _)| *at > seconds - 3.0);
            (last.iter().map(|(_, took)| took).sum::<f32>() / last.len() as f32, changes)
        }
    }

    #[test]
    fn a_slow_card_gets_to_sixty_and_stays_there() {
        for screen in [GOAL, 1000.0 / 144.0, 0.01] {
            let mut pace = Pace::default();
            let slow = Computer { rest: 5.0, pixels: 14.0, processor: 3.0, screen };
            let (took, _) = slow.run(&mut pace, 20.0);
            assert!(took < GOAL * 1.05, "{took} with {screen}");
            assert!(pace.steps > 0 && pace.steps < STEPS, "{}", pace.steps);
            // then it does not go back and forth
            let (took, changes) = slow.run(&mut pace, 60.0);
            assert!(took < GOAL * 1.05 && changes == 0, "{took} {changes}");
            // and with less to draw the picture is whole again
            Computer { pixels: 5.0, ..slow }.run(&mut pace, 40.0);
            assert_eq!(pace.scale(), 1.0);
        }
    }

    #[test]
    fn it_tries_less_and_less_often_what_did_not_go_well() {
        // the card says that there is time, and there is not
        let mut pace = Pace { steps: 2, ..Default::default() };
        let mut changes = vec![];
        for i in 0..240 * 60 {
            let steps = pace.steps;
            let took = if steps < 2 { 19.0 } else { GOAL };
            pace.frame(took, 10.9, GOAL);
            if pace.steps < steps {
                changes.push(i / 60);
            }
        }
        assert!(changes.len() >= 3 && changes.len() <= 7, "{changes:?}");
        assert!(changes.windows(3).all(|w| w[2] - w[1] + 2 >= w[1] - w[0]), "{changes:?}");
    }

    #[test]
    fn the_picture_stays_whole_when_fewer_pixels_would_not_help() {
        // the game itself takes long
        let mut pace = Pace::default();
        let busy = Computer { rest: 2.0, pixels: 6.0, processor: 25.0, screen: 0.01 };
        assert_eq!((busy.run(&mut pace, 20.0).1, pace.steps), (0, 0));
        // a screen with 50 pictures per second: it tries, and gives up for a good while
        let screen = Computer { rest: 5.0, pixels: 8.0, processor: 3.0, screen: 20.0 };
        screen.run(&mut pace, 10.0);
        assert_eq!(pace.steps, 0);
        assert_eq!(screen.run(&mut pace, 15.0).1, 0);
        // the frame has more to do after the card is ready: with fewer pixels it gets there, and only
        // now and then tries one step more
        let mut pace = Pace::default();
        let mut late = 0;
        for i in 0..60 * 60 {
            let card = 4.0 + 13.0 * pace.scale().powi(2);
            pace.frame(card + 6.0, card, GOAL);
            late += (i >= 60 * 6 && card + 6.0 > GOAL * 1.04) as u32;
        }
        assert!(late < 54 * 60 / 10, "{late}");
        // a card without a clock
        let mut pace = Pace::default();
        (0..2000).for_each(|_| pace.frame(30.0, 0.0, GOAL));
        assert_eq!(pace.steps, 0);
        // frames that take long now and then
        (0..2000).for_each(|i| pace.frame(if i % 40 == 0 { 120.0 } else { GOAL }, 14.0, GOAL));
        assert_eq!(pace.steps, 0);
        // a window that was hidden
        (0..200).for_each(|_| pace.frame(1000.0, 14.0, GOAL));
        assert_eq!(pace.steps, 0);
    }
}
