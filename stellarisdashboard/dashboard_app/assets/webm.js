// Writes a WebM file with one VP9 video track from encoded frames (WebCodecs), for the timelapse export.
//
// All frames are known before the file is written, so it has its duration, and the index for seeking (Cues)
// comes first. The format: https://www.matroska.org/technical/elements.html
//
// A plain script that defines window.webmFile; Node loads it with require() for the tests in test/js.
(function () {
    "use strict";

    var MAX_BLOCK_OFFSET = 32767; // ms: the time of a block in its cluster is a signed 16 bit number

    function byteLength(parts) {
        return parts.reduce(function (sum, part) { return sum + part.byteLength; }, 0);
    }

    // An element is a list of byte arrays, so that the video data is never copied. Sizes and integers always
    // take 8 bytes: the size of an element does not depend on its values.
    function element(id, parts) {
        var idBytes = [];
        for (; id > 0; id = Math.floor(id / 256)) idBytes.unshift(id % 256);
        var header = new Uint8Array(idBytes.length + 8);
        header.set(idBytes);
        new DataView(header.buffer).setBigUint64(idBytes.length, BigInt(byteLength(parts)));
        header[idBytes.length] = 1; // marks a size of 8 bytes
        return [header].concat(parts);
    }

    function master(id, children) {
        return element(id, [].concat.apply([], children));
    }

    function uint(id, value) {
        var data = new Uint8Array(8);
        new DataView(data.buffer).setBigUint64(0, BigInt(Math.round(value)));
        return element(id, [data]);
    }

    function float(id, value) {
        var data = new Uint8Array(8);
        new DataView(data.buffer).setFloat64(0, value);
        return element(id, [data]);
    }

    function string(id, value) {
        return element(id, [new TextEncoder().encode(value)]);
    }

    function simpleBlock(frame, clusterTime) {
        var header = new Uint8Array(4);
        header[0] = 0x81; // track 1
        new DataView(header.buffer).setInt16(1, frame.time - clusterTime);
        header[3] = frame.key ? 0x80 : 0;
        return element(0xa3, [header, frame.data]);
    }

    // video: {width, height, frameMs}, frames: [{time: ms, key, data: Uint8Array}] in the order of time, the
    // first one a key frame. Returns the file as a list of byte arrays, for a Blob.
    function webmFile(video, frames) {
        var clusters = []; // {time, key, frames}, a new one at each key frame
        frames.forEach(function (frame) {
            var last = clusters[clusters.length - 1];
            if (!last || frame.key || frame.time - last.time > MAX_BLOCK_OFFSET) {
                last = {time: frame.time, key: frame.key, frames: []};
                clusters.push(last);
            }
            last.frames.push(frame);
        });
        var clusterElements = clusters.map(function (cluster) {
            return master(0x1f43b675, [uint(0xe7, cluster.time)].concat(
                cluster.frames.map(function (frame) { return simpleBlock(frame, cluster.time); })
            ));
        });

        var info = master(0x1549a966, [
            uint(0x2ad7b1, 1e6), // TimestampScale: times are in ms
            float(0x4489, frames.length ? frames[frames.length - 1].time + video.frameMs : 0), // Duration
            string(0x4d80, "stellaris-dashboard"), // MuxingApp
            string(0x5741, "stellaris-dashboard"), // WritingApp
        ]);
        var tracks = master(0x1654ae6b, [
            master(0xae, [
                uint(0xd7, 1), // TrackNumber
                uint(0x73c5, 1), // TrackUID
                uint(0x83, 1), // TrackType: video
                uint(0x9c, 0), // FlagLacing
                string(0x86, "V_VP9"), // CodecID
                uint(0x23e383, video.frameMs * 1e6), // DefaultDuration in ns
                master(0xe0, [uint(0xb0, video.width), uint(0xba, video.height)]),
            ]),
        ]);

        // the position of each cluster, counted from the start of the segment's content
        function cues(firstCluster) {
            var position = firstCluster;
            var points = [];
            clusters.forEach(function (cluster, i) {
                if (cluster.key) {
                    points.push(master(0xbb, [
                        uint(0xb3, cluster.time),
                        master(0xb7, [uint(0xf7, 1), uint(0xf1, position)]),
                    ]));
                }
                position += byteLength(clusterElements[i]);
            });
            return master(0x1c53bb6b, points);
        }
        var firstCluster = byteLength(info) + byteLength(tracks) + byteLength(cues(0));

        return master(0x1a45dfa3, [
            uint(0x4286, 1), // EBMLVersion
            uint(0x42f7, 1), // EBMLReadVersion
            uint(0x42f2, 4), // EBMLMaxIDLength
            uint(0x42f3, 8), // EBMLMaxSizeLength
            string(0x4282, "webm"),
            uint(0x4287, 4), // DocTypeVersion
            uint(0x4285, 2), // DocTypeReadVersion
        ]).concat(master(0x18538067, [info, tracks, cues(firstCluster)].concat(clusterElements)));
    }

    if (typeof module === "object") module.exports = webmFile;
    else window.webmFile = webmFile;
})();
