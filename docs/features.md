<!-- Made by `cargo xtask sync` from what the plugins say of themselves (the `help` or
`description` of their `about()`): change it there. -->

# Features

What each tool and command is for. In the app, press **Ctrl+K** to find any of them by name,
or open Help → Controls for every shortcut.

## Select

| | Key | |
|---|---|---|
| **Box Select** | Q | Drag a rectangle to select the splats inside it. Shift adds to the selection, Ctrl subtracts from it, and both together keep only what's in both. A click selects the splat seen there, and another click the one behind it. Q switches between Box, Brush and Lasso Select. |
| **Brush Select** | Q | Paint over splats to select them. Shift adds to the selection and Ctrl subtracts from it. |
| **Lasso Select** | Q | Draw around splats to select them. Shift adds to the selection and Ctrl subtracts from it. A click selects the splat seen there. |
| **Select Similar** | K | Click a splat to select every splat like it: one click on the sky takes all of it. It goes by color, and optionally by size, opacity and distance. Changing the tolerances afterwards selects again around the same spot. |
| **Separate** |  | Selects an object apart from what it rests on, such as a chair on its floor. Paint a stroke on the object, then one on its surroundings with Ctrl held. More strokes correct what was missed or taken wrongly. |
| **Outer Shell** |  | Selects the faces of a mesh that can't be seen from outside, such as the inside of a scanned building, to delete them or split them off. |
| **Select by Attributes** |  | Selects the splats that pass every rule you add, on color, opacity, size, shape or position. Each rule's range is picked on a histogram, and the selection follows as you change it. Good for finding splats that are faint, huge or stretched. |

## Transform

| | Key | |
|---|---|---|
| **Move** | W | Drag the gizmo to move the selection, or the active layer or object when nothing is selected. Hold D to change the gizmo's own axes. The Placement section takes exact numbers. |
| **Rotate** | E | Turns the selection, or the active object, with a gizmo. |
| **Scale** | R | Scales the selection, or the active object, with a gizmo. |
| **Align** |  | Fits one scan to another. Click a spot on the part to move, then the same spot on the part it should match, for three or more pairs. A preview shows the fit before it's applied. |
| **Lattice** | T | Fits a cage of points around the selection; dragging the points bends what's inside. Enter applies the result as one step, and Escape drops it. |
| **Level** |  | Turns the scene so that its floor is level: click the floor once, click three or more points on it, or select a patch of it first. The Wall mode then turns the scene so that a wall faces along an axis. |

## Clean up

| | Key | |
|---|---|---|
| **Crop** | C | Adds a crop volume, a box or a sphere, to the active layer. The first goes around the selection or the layer, square to the scene's axes, and keeps what's inside it; more of them cut away what's inside. Meshes are cut right at its surface, splats are kept or cut whole. What's cut is only deleted once you apply the cut: until then a volume can be moved, resized or removed, and cut splats show as faint gray ghosts while one is active. |
| **Fill Holes** |  | Patches holes in a selected, roughly flat surface, such as a floor or a wall, as a new layer. Only holes with surface all around them are filled, unless you choose to fill along the edges too. |
| **Decimate** |  | Merges neighbouring splats down to the count or percentage you choose, while keeping the look. Refine then trains the splats that are left to look like the original. |

## Color

| | Key | |
|---|---|---|
| **Paint** | P | Paints or tints splats and mesh faces, or changes how opaque splats are. Blend smooths blotches and seams, and Stamp copies colors from elsewhere in the scene. Ctrl+click picks up the color under the brush, from any layer, or sets where Stamp copies from. |
| **Bake Lighting** |  | Bakes the active splat layer's relit look (the Scene's Relight) into its splats' colors, so it looks the same in other splat viewers and in what you export. |

## Measure

| | Key | |
|---|---|---|
| **Measure** | U | Click points on the surface to measure between them, or measure square to a plane, such as the height between two floors. Set length scales the scene from one length you know, and Keep saves a measurement with the project. |

## Create

| | |
|---|---|
| **Primitives** | Adds a plane, disc, box, sphere or cylinder, made of splats or triangles, as a new layer. Splats patch holes, such as ground that no photo saw; meshes make simple stand-ins, such as blockers over windows. |
| **Splats from Mesh** | Bakes the active mesh layer, lit as the viewport shows it, into splats that standard splat viewers can show. Refine then trains them to match the mesh, which sharpens edges. |
| **Mesh from Splats** | Turns the selected splats, or the active layer's, into a smooth, closed mesh as a new layer. You choose how fine the mesh is and how much to simplify it. |

## Output

| | |
|---|---|
| **Save View** | Keeps the viewport's camera as a view of the scene, to go back to and render from. |
| **New Camera Path** | Starts a camera path at the viewport's camera: move the playhead on its timeline, frame the next view, and add it as a key. |
| **Render Image** | Saves the view as an image file, as the viewport shows it without its grid and handles. |
| **Render Video** | Flies the camera along a camera path and saves what it sees as an MP4 video. Make the path first, with New Camera Path. |

## In the menus

### File

| | |
|---|---|
| **Attach Capture (COLMAP)…** | Attaches the dataset the active splat layer was trained from: cameras, sparse points, depth and normal priors. |

### Edit

| | Key | |
|---|---|---|
| **Cut** | Ctrl+X | Copies the selected splats and faces, then deletes them. |
| **Copy** | Ctrl+C | Copies the selected splats and faces. |
| **Paste as New Layer** | Ctrl+V | Adds the copied splats and faces as new layers. |
| **Duplicate to New Layer** | Ctrl+D | Copies the selected splats and faces to new layers. |
| **Select All** | Ctrl+A | Selects every splat and face of the active layer. |
| **Select None** | Ctrl+Shift+A | Deselects everything. |
| **Invert Selection** | Ctrl+I | Selects what isn't selected in the active layer, in place of what is. |
| **Select Linked** | Ctrl+L | Adds every splat that touches the selection, directly or through others. Select a floater to get its whole island, or select the scene and invert to get every floater apart from it. |
| **Grow Selection** | + | Adds the splats touching the selection. |
| **Shrink Selection** | − | Deselects the selected splats that touch unselected ones. |
| **Delete Selected** | Delete | Deletes the selected splats and faces. |
| **Split Off Selected** | J | Moves the selected splats and faces to a new layer of their own. |
| **Hide Selected** | H | Hides the selected splats and faces. |
| **Hide Unselected** | Shift+H | Hides the active layer's splats and faces that aren't selected. |
| **Unhide All** | Alt+H | Shows the active layer's hidden splats and faces again. |
| **Lock Selected** | L | Locks the selected splats and faces, so that they can't be selected or changed. |
| **Unlock All** | Alt+L | Unlocks the active layer's locked splats and faces. |

### View

| | Key | |
|---|---|---|
| **Frame Selection** | F | Fits the selection in view, or the whole scene when nothing is selected. |
| **Frame Scene** | Home | Fits the whole scene in view. |
| **Orthographic** | 5 | Shows the scene without perspective: things farther away aren't smaller. |
| **Mip-Splatting Filter** | M | For scenes trained with Mip-Splatting or gsplat's antialiased mode. Standard 3DGS scenes look thin and faint with it on. |
| **Splat Rings** | O | Draws a ring at the edge of every splat, faint ones too: shows where splats reach, e.g. those poking through a roof. |
| **Front** | 1 | Looks at the scene from the front. |
| **Back** | Ctrl+1 | Looks at the scene from the back. |
| **Right** | 3 | Looks at the scene from the right. |
| **Left** | Ctrl+3 | Looks at the scene from the left. |
| **Top** | 7 | Looks at the scene from above. |
| **Bottom** | Ctrl+7 | Looks at the scene from below. |

## Panels

The column on the right lists the scene, and shows the settings of what you pick in it.

### The list

| | |
|---|---|
| **Layers** | Lists the scene's layers and what belongs to them: mesh nodes, crop volumes, measurements, saved views and camera paths. Show, hide, rename, reorder and merge layers here, or reduce how much a splat layer's color depends on the view (its SH bands). |

### Settings of the scene

| | |
|---|---|
| **Environment** | The sky and surroundings that light the meshes: an HDRI, the splats or the default sky. |
| **Units** | How many scene units make a meter: the scene's real-world size. |
| **Up Axis** | Which way is up in the scene, if it opens on its side or upside down. |
| **Sun** | The sun's direction, strength and color, and its shadows. |
| **Relight** | Lights splats by the environment and the sun, as the meshes are, instead of keeping the light they were captured in. Bake Lighting then keeps the result in their colors. |
| **Contact Shadows** | Soft shadows from the sky between meshes and splats. |
| **Exposure** | How bright the lit picture is, and its tone mapping. |

### Settings of layers and other objects

| | |
|---|---|
| **Capture** | The COLMAP dataset the layer was trained from: shows its cameras in the scene, and checks the splats' depth against it. File → Attach Capture attaches one, in the desktop app. |
| **Keys** | The active camera path's length and keys: the cameras it goes through, and when. |
| **Look** | The active layer's hue, saturation, brightness and opacity. |
| **Measurement** | What the active measurement measures, and its points. |
| **Placement** | Exact position, rotation and scale of the selection or layer. |
| **Viewpoint** | The active view's camera: where it is, what it looks at and how much it takes in. |
| **Volume** | The active crop volume: its shape, what it keeps, its size, position and rotation. |
| **Light** | How the active layer takes part in lighting: contact shadows and relighting. |

## Moving around

| | |
|---|---|
| **Middle drag** | Orbit, whatever tool is active |
| **Shift + middle drag** | Pan |
| **Ctrl + middle drag** | Zoom |
| **Middle click** | Focus on the point under the cursor |
| **Alt + left** | Same as the middle button (mice without one, laptops) |
| **Right drag** | Fly: WASD and Q/E move, Shift/Ctrl change speed, wheel = speed |
| **Tab while flying** | Walk: Space jump, Ctrl crouch, E take off, wheel = size |
| **Wheel** | Zoom (towards the cursor with Zoom to the cursor, in Preferences) |
| **Two fingers** | Orbit, Shift pan, Ctrl zoom (trackpad: Scroll with, in Preferences) |
| **Pinch** | Zoom |
| **View cube** | Click a face: look from that side; drag: orbit |

## File formats

| | Files | Opens | Saves |
|---|---|:-:|:-:|
| **Splats:** 3DGS PLY | `.ply` | ✓ | ✓ |
| **Splats:** SPZ (compressed) | `.spz` | ✓ | ✓ |
| **Splats:** .splat (no view-dependent color) | `.splat` | ✓ | ✓ |
| **Splats:** SOG (PlayCanvas, compressed) | `.sog` | ✓ | ✓ |
| **Splats:** Compressed PLY (PlayCanvas) | `.ply` | ✓ | ✓ |
| **Splats:** .ksplat (GaussianSplats3D) | `.ksplat` | ✓ |  |
| **Splats:** glTF splats (.glb) | `.glb` |  | ✓ |
| **Meshes:** glTF binary (.glb) | `.glb`, `.gltf` | ✓ | ✓ |
| **Meshes:** PLY mesh | `.ply` | ✓ | ✓ |
| **Meshes:** Wavefront OBJ | `.obj` | ✓ |  |
| **Scene:** Gausswerk project | `.gwproj` | ✓ | ✓ |
| **Scene:** glTF scene (.glb) | `.glb` |  | ✓ |

## Command line

`gwcli` inspects, converts and batch-processes splat files without a window: `gwcli --help` lists what it does.
