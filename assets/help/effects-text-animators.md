# Effects: text animators

A text animator changes some of the letters of a text layer, and the part it changes slides along the text over time. That is how typewriters, rising letters, word-by-word reveals and wave effects are made. The words stay editable the whole time.

## Making one

Select a text layer and open the Inspector's Pro section: **Add animator**. A ready-made one is quicker: in the Library choose **Typewriter** (letters appear one by one) or **Text rise** (letters rise and fade in one after another).

## The range

An animator has a **range**: which letters it picks.

- **Units**: characters, words or lines.
- **Start** and **End**: fractions of the text, 0 to 1 (values outside that are allowed, so a range can start outside the text).
- **Offset**: moves the whole range along the text. **Animate the offset** from -1 to 1 and the range sweeps through the text.
- **Shape**: how fully a letter is picked. Square is all or nothing; ramp up, ramp down, triangle and smooth pick letters gradually, so the effect fades in at the edges of the range.

## What picked letters get

Position (x and y), scale, rotation, opacity, colour (its alpha is the strength), tracking (extra space after each letter) and blur. Several animators on one layer add together; there can be up to eight.

## An example

1. Add an animator with opacity 0 and position y 40.
2. Key its offset at frame 0 as -1 and at frame 30 as 1, with an easy ease.
3. Play: the letters rise into place one after another.

## Notes

- Text with animators stays text; PDF export writes it as outlines.
- Blur is drawn as a few faint copies, so it is an approximation.
- Animators are per layer. To animate a single word differently, put it in its own text layer.
- Reachable from agents through `text_animator_add`, `text_animator_remove` and the property ids `text/animator/N/<setting>`.
