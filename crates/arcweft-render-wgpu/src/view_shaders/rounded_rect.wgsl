fn ellipse_corner_distance(local: vec2<f32>, center: vec2<f32>, radius: vec2<f32>) -> f32 {
    let safe_radius = max(radius, vec2<f32>(0.0001));
    let normalized = (local - center) / safe_radius;
    return (length(normalized) - 1.0) * min(safe_radius.x, safe_radius.y);
}

fn rounded_edge_distance(
    local: vec2<f32>,
    size: vec2<f32>,
    radii_top: vec4<f32>,
    radii_bottom: vec4<f32>,
) -> f32 {
    let tl = radii_top.xy;
    let tr = radii_top.zw;
    let br = radii_bottom.xy;
    let bl = radii_bottom.zw;
    if (local.x < tl.x && local.y < tl.y && min(tl.x, tl.y) > 0.0001) {
        return ellipse_corner_distance(local, tl, tl);
    }
    if (local.x > size.x - tr.x && local.y < tr.y && min(tr.x, tr.y) > 0.0001) {
        return ellipse_corner_distance(local, vec2<f32>(size.x - tr.x, tr.y), tr);
    }
    if (local.x > size.x - br.x && local.y > size.y - br.y && min(br.x, br.y) > 0.0001) {
        return ellipse_corner_distance(local, size - br, br);
    }
    if (local.x < bl.x && local.y > size.y - bl.y && min(bl.x, bl.y) > 0.0001) {
        return ellipse_corner_distance(local, vec2<f32>(bl.x, size.y - bl.y), bl);
    }
    let edges = max(-local, local - size);
    return length(max(edges, vec2<f32>(0.0))) + min(max(edges.x, edges.y), 0.0);
}

fn rounded_alpha(
    local: vec2<f32>,
    size: vec2<f32>,
    radii_top: vec4<f32>,
    radii_bottom: vec4<f32>,
) -> f32 {
    let safe_size = max(size, vec2<f32>(0.0001));
    if (any(local < vec2<f32>(0.0)) || any(local > safe_size)) { return 0.0; }
    return 1.0 - smoothstep(0.0, 1.0, rounded_edge_distance(local, safe_size, radii_top, radii_bottom));
}
