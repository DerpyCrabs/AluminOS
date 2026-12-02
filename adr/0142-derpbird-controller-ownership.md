# DerpBird controller ownership

A native browser view opened by the embedding for the trusted DerpBird page owns
one Rust controller through its request callback. The view owner thread makes
all requests synchronously and destroys the opaque allocation when it releases
the callback. The DerpBird WebUI checks the active document identity before
dispatch. The view also checks the committed URL and pending navigation.

The request buffer belongs to C++ for the duration of the call. Rust borrows the
controller exclusively while it handles the request. The reply callback parses
the borrowed result before returning and never calls back into the controller.
C++ sends events and completes the WebUI request after Rust returns. A content
view receives no controller. Rust keeps tab state independent of WebContent.

The OS owner allocates each content view identity before native creation. A
closed tab drops its routing entry and transfers the identity to the window's
retirement list. The owner retries queue admission, waits for WebContent and
GPU completion, then releases the native token. Closing the parent drains this
list before completing the desktop close. Pointer coordinates and keyboard
focus use the layout committed with the displayed frame.
