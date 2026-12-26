# Find and tag photos on the Map

Press **M** in Library or choose **Show on Map** from a photo’s menu. The offline map follows your current source and filters. Drag to pan, scroll or pinch to zoom, and double-click to zoom in. **Fit photos** returns to the full extent of the source. A pin’s thumbnail shows its photo, and a number shows a group. Click a group to select its photos in the filmstrip or double-click to zoom to it.

Use **Untagged** to show filmstrip photos without GPS. Select photos and drag them onto the map, or right-click a place on the map and choose **Place selected photos here**. From Grid, drag over the Map button to open the map, then drop where the photos belong. Drag a pin to move its photos. Laika asks for confirmation before moving the group. **Copy Location**, **Paste Location**, and **Remove Location** are in the photo and map menus. Undo reverses the whole operation.

Search for a city, region, country, or coordinates. Saved and recent destinations appear first. The **Places** tree groups photos by country, region, and city. Smart collections can match a **Place name** or a **Within distance of place** rule such as `20 km of Lisbon`. The Metadata panel shows a small map for the active photo. Timeline events use place names when available and split automatic events when consecutive located captures are more than 50 km apart. Use **Day route** to connect located photos from the active photo’s shooting day, in capture order.

## Tracks and suggestions

Choose **GPX…** to load one or more GPX track files. Select the photos to match. Enter the camera’s time zone if the photos lack a UTC offset, a signed correction in seconds for its clock, and the largest acceptable gap between track points. The preview shows where photos would land before you apply. **Adjust capture times** also updates those photos’ capture timestamps in the same undo step.

Choose **Suggest locations** to preview tagging unlocated photos from a located capture in the same event or within 15 minutes. An event heading offers the command for its whole group. Laika applies suggestions only after confirmation. Suggested place names appear in Metadata. Use **Use suggested place names** in the Location metadata view to accept them. Settings also offers automatic acceptance for new imports and edits.

## Saved places and online detail

Right-click the map and choose **Save Place Here…**. Enter a name and radius in kilometres, such as `Studio, 0.2`. Right-click a saved place in the left panel to mark it private or remove it. Use **At Studio** on the map to tag the selected photos. Photos within a private place export without GPS and IPTC location fields. When the Original preset would expose a private location, Laika renders a JPEG with the location removed instead.

**Online detail** starts off. Enabling it shows the tile provider and what the request contains. Laika requests map images only for the visible area at detailed zoom levels. **Tile source…** accepts an HTTPS XYZ template and the provider’s attribution, separated by `|`. Changing the provider requires fresh consent. **Tile archive…** opens a local raster MBTiles file without a connection. Settings lets you set the download cache cap.
