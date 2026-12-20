# Effects: your first five minutes

This walkthrough makes a short animation from nothing. You need no other page; the later pages go deeper. The hub is [Effects and animation](topic:effects-and-animation).

## 1. Switch to the Effects persona

Click **Effects** in the persona row (or use the command palette, `Ctrl+K`, and type "Effects"). The canvas becomes the viewer, a timeline appears along the bottom, and an Inspector and a Library appear on the right. If you would rather start from a finished piece, open **File > Open Example** and pick one; every example is described in [Example projects](topic:effects-examples).

## 2. Make a document and set the length

File > New Document, any size (1920 x 1080 is a good video size). In the timeline header set the frame rate (24 or 30), the length (3 seconds is plenty) and switch Loop on if you want it to repeat.

## 3. Draw something

Use the Shape tool for a circle and the Text tool for a title. They are ordinary layers, exactly as in the other personas.

## 4. Make the first key

Put the playhead on frame 0 (`Home`). Select the circle, open its row in the timeline with the triangle and press the **stopwatch** of Position. That makes the first key: the circle is now animated.

## 5. Move it

Drag the playhead to about two seconds. With the Move tool drag the circle somewhere else. Because Position is animated, the move becomes a second key. Press Space: the circle glides from the first place to the second.

## 6. Soften it

Select both keys (drag a box round them or Shift+click) and press `F9`. Easy ease makes the circle start and stop gently instead of moving at one speed.

## 7. Add a ready-made move

Select the title and open the Library. Pick **Glide in** or **Spring pop**: the title gets its keys at the playhead and you can drag them in the timeline like your own.

## 8. Show it to someone

Use **Render...** in the timeline header, pick a format (an animated picture or a video) and add the job to the queue; or File > Save to keep the project. Details are in [Render queue and video export](topic:effects-render).

## Good to know

- Everything you change is one undo step, keys included. Moving the playhead is never an undo step.
- Nothing about the layers changed: animation is a set of keys on top of the document, saved in the `.nvp` file.
- Stuck? `Ctrl+K` finds any command, and `F1` opens the page for what you are doing.
