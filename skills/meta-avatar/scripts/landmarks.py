"""MediaPipe and OpenCV primitives. Paths use argv, stdin/stdout JSON contains numeric arrays only.
Rust owns timing, judgement, crop coordinates, label glyphs, colors, grid layout and composition.
"""
import json
import sys

import numpy as np

request = json.load(sys.stdin)
op = request[0]
if op == 0:
    w, h = request[1:3]
    import mediapipe as mp
    from mediapipe.tasks.python import BaseOptions, vision
    options = vision.FaceLandmarkerOptions(
        base_options=BaseOptions(model_asset_path=sys.argv[2]),
        running_mode=vision.RunningMode.IMAGE, num_faces=1)
    result = []
    with vision.FaceLandmarker.create_from_options(options) as model:
        with open(sys.argv[1], "rb") as source:
            while True:
                raw = source.read(w * h * 3)
                if not raw:
                    break
                image = np.frombuffer(raw, np.uint8).reshape(h, w, 3)
                detected = model.detect(mp.Image(image_format=mp.ImageFormat.SRGB, data=np.ascontiguousarray(image)))
                result.append([[p.x, p.y, p.z] for p in detected.face_landmarks[0]] if detected.face_landmarks else [])
    print(json.dumps(result, allow_nan=False))
else:
    import cv2
    if op == 3:
        dimensions = []
        with open(sys.argv[1], "wb") as target:
            for path in sys.argv[2:]:
                image = cv2.imdecode(np.fromfile(path, np.uint8), cv2.IMREAD_COLOR)
                dimensions.append([] if image is None else [image.shape[1], image.shape[0]])
                if image is not None:
                    target.write(cv2.cvtColor(image, cv2.COLOR_BGR2RGB).tobytes())
        print(json.dumps(dimensions))
        sys.exit(0)
    w, h = request[1:3]
    image = np.fromfile(sys.argv[1], np.uint8).reshape(h, w, 3)
    if op == 1:
        box, glyphs, size, rect, background, color, origin, font, scale, weight, line = request[3:]
        crop = image[box[1]:box[3], box[0]:box[2]] if box else np.zeros((size[1], size[0], 3), np.uint8)
        cell = cv2.resize(crop, tuple(size))
        cv2.rectangle(cell, tuple(rect[:2]), tuple(rect[2:]), background, -1)
        cv2.putText(cell, ''.join(map(chr, glyphs)), tuple(origin), font, scale, color, weight, line)
        cell.tofile(sys.argv[2])
    else:
        if not cv2.imwrite(sys.argv[2], cv2.cvtColor(image, cv2.COLOR_RGB2BGR)):
            raise RuntimeError("image encoding failed")
    print("1")
