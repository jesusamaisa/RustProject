"""PyTorch .pt dosyasındaki tensörleri torch kurmadan safetensors'a çevirir.

.pt bir pickle içerir ve normal yükleme kod çalıştırabilir. Burada bütün sınıflar
etkisiz yer tutucularla değiştirilir; dosyadan hiçbir kod çalışmaz.

Kullanım: python python/pt2safetensors.py model.pt model.safetensors
"""
import json
import pickle
import struct
import sys
import zipfile
from collections import OrderedDict

# torch depo türü -> (safetensors türü, bayt)
TYPES = {"FloatStorage": ("F32", 4), "HalfStorage": ("F16", 2), "BFloat16Storage": ("BF16", 2)}


class Stub:
    """Her sınıf ve işlevin yerine geçer; yalnızca durumunu saklar."""

    def __init__(self, *args, **kwargs):
        pass

    def __setstate__(self, state):
        if isinstance(state, dict):
            self.__dict__.update(state)

    def __setitem__(self, key, value):
        self.__dict__[key] = value

    def append(self, value):
        pass

    def extend(self, values):
        pass


class Tensor:
    def __init__(self, storage, offset, shape, stride, *rest):
        self.storage, self.offset, self.shape, self.stride = storage, offset, shape, stride


class Unpickler(pickle.Unpickler):
    def find_class(self, module, name):
        if (module, name) == ("collections", "OrderedDict"):
            return OrderedDict
        if module == "torch._utils" and name in ("_rebuild_tensor_v2", "_rebuild_tensor"):
            return Tensor
        if module == "torch._utils" and name == "_rebuild_parameter":
            return lambda data, *rest: data
        if name.endswith("Storage"):
            return name
        return type(name, (Stub,), {})

    def persistent_load(self, pid):
        return pid  # ("storage", tür, anahtar, aygıt, eleman sayısı)


def walk(node, path, out):
    """nn.Module ağacını ya da düz state_dict'i gezer."""
    if isinstance(node, Tensor):
        out[".".join(path)] = node
    elif isinstance(node, dict):
        for key, value in node.items():
            walk(value, [*path, str(key)], out)
    elif isinstance(node, Stub):
        for part in ("_parameters", "_buffers", "_modules"):
            walk(node.__dict__.get(part), path, out)


def contiguous(t):
    step = 1
    for size, stride in zip(reversed(t.shape), reversed(t.stride)):
        if size != 1 and stride != step:
            return False
        step *= size
    return True


def main():
    with zipfile.ZipFile(sys.argv[1]) as z:
        pkl = next(n for n in z.namelist() if n.endswith("/data.pkl"))
        with z.open(pkl) as f:
            root = Unpickler(f).load()
        if isinstance(root, dict):
            root = root.get("ema") or root.get("model") or root.get("state_dict") or root
        tensors = {}
        walk(root, [], tensors)
        header, blobs, position = {}, [], 0
        for name, t in sorted(tensors.items()):
            _, kind, key, _, _ = t.storage
            if kind not in TYPES or not contiguous(t):
                print(f"atlandı: {name} ({kind})", file=sys.stderr)
                continue
            dtype, width = TYPES[kind]
            count = 1
            for size in t.shape:
                count *= size
            raw = z.read(pkl.replace("data.pkl", f"data/{key}"))
            raw = raw[t.offset * width : (t.offset + count) * width]
            end = position + len(raw)
            header[name] = {"dtype": dtype, "shape": list(t.shape), "data_offsets": [position, end]}
            blobs.append(raw)
            position = end
    text = json.dumps(header).encode()
    text += b" " * (-len(text) % 8)
    with open(sys.argv[2], "wb") as f:
        f.write(struct.pack("<Q", len(text)) + text)
        f.writelines(blobs)
    print(f"{len(header)} tensör, {position} bayt")


if __name__ == "__main__":
    main()
