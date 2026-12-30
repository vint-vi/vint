// Generated from enginehook-settings by the launcher_graphics example.
namespace Vint.Launcher
{
    internal static partial class NativeGraphics
    {
        static Row[] Catalog() => new Row[] {
            new Row("title.ambient_lighting", "Light", "Ambient lighting", "Ambient light quality", "low|medium|high|ultra", "medium|medium|medium|medium", "", "low|medium|high|ultra"),
            new Row("title.sun_cascades", "Shadows", "Sun shadows", "Quality of the sun's shadows", "low|medium|high|ultra", "medium|high|high|high", "", "medium|medium|high|ultra"),
            new Row("title.global_illumination", "Light", "Global illumination", "Indirect (bounced) light quality", "low|medium|high|ultra", "medium|medium|medium|high", "", "low|medium|high|ultra"),
            new Row("title.hair", "Hair and particles", "Hair", "Hair rendering; Ultra sets one extra hair mode", "low|medium|high|ultra", "medium|high|high|high", "", "low|medium|high|ultra"),
            new Row("title.lighting", "Light", "Lighting", "Lighting quality; Low turns some lighting terms off", "low|medium|high|ultra", "medium|medium|medium|high", "", "low|medium|high|ultra"),
            new Row("title.local_light_maps", "Shadows", "Local light shadows", "Shadows of lamps and local lights; Ultra: factor 1.5", "low|medium|high|ultra", "low|high|high|medium", "", "low|medium|high|ultra"),
            new Row("title.planar_reflections", "Reflections", "Mirrors", "Mirror (planar) reflection quality", "low|medium|high|ultra", "high|high|high|high", "", "low|medium|high|ultra"),
            new Row("title.particles", "Hair and particles", "Particles", "Particle effect quality (smoke, sparks, fire)", "low|medium|high|ultra", "medium|medium|medium|high", "", "low|medium|high|ultra"),
            new Row("title.reflections", "Reflections", "Reflections", "Reflection maps: Low 128 px, Medium and up 256 px", "low|medium|high|ultra", "low|low|low|high", "", "low|medium|high|ultra"),
            new Row("title.taa", "Camera effects", "Temporal AA", "Temporal anti-aliasing; Off leaves jagged edges", "off|reduced|on", "on|on|on|on", "", ""),
            new Row("title.tessellation", "World", "Tessellation", "Surface tessellation step: 4, 2, 1, 0.5 (Low..Ultra)", "low|medium|high|ultra", "low|high|high|high", "", "low|medium|high|ultra"),
            new Row("title.decals", "World", "Decals", "Decal quality (marks, dirt and damage on surfaces)", "low|medium|high|ultra", "title|title|title|high", "", "low|medium|high|ultra"),
            new Row("title.particle_lighting", "Hair and particles", "Particle lighting", "How particles are lit", "low|medium|high|ultra", "low|high|high|high", "", "low|medium|high|ultra"),
            new Row("title.terrain", "World", "Terrain", "Terrain detail", "low|medium|high|ultra", "low|medium|medium|medium", "", "low|medium|high|ultra"),
            new Row("title.trees", "World", "Trees", "Tree detail", "low|medium|high|ultra", "low|medium|medium|medium", "", "low|medium|high|ultra"),
            new Row("title.imposters", "World", "Imposters", "Flat stand-ins drawn for distant objects", "low|medium|high|ultra", "low|medium|medium|medium", "", "low|medium|high|ultra"),
            new Row("title.volumetrics_lighting", "Fog and air", "Volumetrics lighting", "Lighting inside fog and light shafts", "low|medium|high|ultra", "low|medium|medium|medium", "", "low|medium|high|ultra"),
            new Row("title.volumetrics_raymarch", "Fog and air", "Volumetrics raymarch", "Sampling of fog and light shafts", "low|medium|high|ultra", "medium|medium|medium|medium", "", "low|medium|high|ultra"),
            new Row("title.water_lighting", "Water", "Water lighting", "How water is lit", "low|medium|high|ultra", "high|high|high|high", "", "low|medium|high|ultra"),
            new Row("title.water_simulation", "Water", "Water simulation", "Water motion (waves, ripples)", "low|medium|high|ultra", "medium|high|high|high", "", "low|medium|high|ultra"),
            new Row("title.rt_structure", "Ray tracing", "RT structure (BVH)", "Experimental: ray-tracing structure detail (RT stays on)", "low|medium|high|ultra", "low|high|high|ultra", "", "low|medium|high|ultra"),
            new Row("title.rt_sun", "Ray tracing", "RT sun quality", "Above Low the sun's shadows are ray traced; RT stays on", "low|medium|high|ultra", "title|title|title|high", "Experimental; ray-traced sun shadows cost GPU time", ""),
            new Row("title.alpha_transmission", "Light", "Light through foliage", "Light through leaves and thin surfaces", "low|medium|high|ultra", "title|title|title|title", "", "low|medium|high|ultra"),
            new Row("title.hair_simulation", "Hair and particles", "Hair simulation", "Hair motion", "low|medium|high|ultra", "low|high|high|high", "", "low|medium|high|ultra"),
            new Row("title.texture_streaming", "Textures", "Texture streaming", "Texture streaming quality", "low|medium|high|ultra", "low|medium|medium|high", "", "low|medium|high|ultra"),
            new Row("title.grass_sun_occlusion", "Shadows", "Grass shadows", "Shadows of grass; Low has none, the others are the same", "low|medium|high", "low|medium|medium|high", "", "low|medium|high|high"),
            new Row("title.draw_distance", "World", "Draw distance (LOD)", "Object detail distance; above 1 keeps detail farther", "0.5|0.75|1|1.25|1.5|2", "1|1|1|1", "Its beyond values are outside the game's own menu range", ""),
            new Row("title.texture_distance", "Textures", "Texture distance", "Texture detail distance; above 1 keeps detail farther", "0.5|0.75|1|1.5|2", "title|title|title|title", "", ""),
            new Row("title.small_cull", "World", "Small object cull", "Objects smaller than this are not drawn; 0 draws all", "0|0.5|1|2|4", "title|title|title|title", "", ""),
            new Row("title.texture_upgrades", "Textures", "Texture upgrades/frame", "Texture detail upgrades the streamer makes a frame", "1|2|5|10|20|40", "title|title|title|20", "", ""),
            new Row("title.screen_space_sun", "Shadows", "Screen-space sun occl.", "Screen-space sun shadow term, 0 to 1", "0|0.25|0.5|0.75|1", "0|0|0|1", "", ""),
            new Row("title.height_map_sun", "Shadows", "Height-map sun occl.", "World height-map sun shadow term, 0 to 1", "0|0.25|0.5|0.75|1", "0|0|0|0", "", ""),
            new Row("title.tinted_alpha_occlusion", "Shadows", "Tinted see-through occl.", "Coloured shadows through tinted glass", "off|on", "off|on|on|on", "", ""),
            new Row("title.particle_occlusion", "Shadows", "Particle sun occlusion", "Particles cast sun shadows", "off|on", "on|on|on|on", "", ""),
            new Row("title.tree_tessellation", "World", "Tree tessellation", "Tessellation of trees", "off|on", "off|off|off|off", "", ""),
            new Row("title.hair_memory", "Hair and particles", "Hair memory", "Video memory kept for hair: about 47 to 126 MB", "low|medium|high|ultra", "low|high|high|high", "Experimental; higher levels take more video memory", ""),
            new Row("title.motion_blur", "Camera effects", "Motion blur", "Blur of things that move fast", "off|on", "title|title|title|title", "Experimental", ""),
            new Row("title.rt_moving_things", "Ray tracing", "RT moving shadows", "Moving things in ray-traced lamp shadows; RT stays on", "off|on", "title|title|title|on", "Experimental", ""),
        };
    }
}
