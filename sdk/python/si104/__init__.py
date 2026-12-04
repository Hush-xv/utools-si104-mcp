"""Windows/Linux USB SDK. All USB/protocol operations use the same native core."""

from __future__ import annotations

import ctypes as C
import ctypes.util
from dataclasses import dataclass
from itertools import islice
import os
from pathlib import Path
import struct
import threading
import weakref

__version__ = "1.0.5"


class Error(RuntimeError):
    def __init__(self, detail):
        super().__init__(bytes(detail.message).decode("utf-8", "replace"))
        self.code = detail.code
        self.backend_code = detail.backend_code
        self.firmware_status = detail.firmware_status
        self.completion_unknown = bool(detail.completion_unknown)


class _Error(C.Structure):
    _fields_ = [
        ("code", C.c_int32),
        ("backend_code", C.c_int32),
        ("firmware_status", C.c_uint16),
        ("completion_unknown", C.c_uint8),
        ("reserved", C.c_uint8),
        ("message", C.c_char * 256),
    ]


class _UsbInfo(C.Structure):
    _fields_ = [
        ("vid", C.c_uint16),
        ("pid", C.c_uint16),
        ("bus", C.c_uint8),
        ("address", C.c_uint8),
        ("serial", C.c_char * 64),
    ]


class _Info(C.Structure):
    _fields_ = [
        ("model", C.c_uint32),
        ("firmware_version", C.c_uint32),
        ("uuid", C.c_uint8 * 16),
        ("serial", C.c_char * 40),
    ]


class _SpiConfig(C.Structure):
    _fields_ = [(n, C.c_uint32) for n in ("data_bits", "sclk_hz", "timeout_ms")] + [
        (n, C.c_uint8)
        for n in (
            "role",
            "cpol",
            "cpha",
            "lsb_first",
            "io_mode",
            "prefer_dma",
            "cs_active_high",
            "reserved",
        )
    ]


class _I2cConfig(C.Structure):
    _fields_ = [
        ("bus_hz", C.c_uint32),
        ("slave_addr", C.c_uint16),
        ("timeout_ms", C.c_uint16),
    ] + [
        (n, C.c_uint8)
        for n in (
            "role",
            "mode",
            "addr_10bit",
            "slave_mode",
            "reg_addr_16bit",
            "data_16bit",
            "data_big_endian",
            "reserved",
        )
    ]


class _Vcc(C.Structure):
    _fields_ = [
        (n, C.c_uint32)
        for n in ("adc_mv", "threshold_mv", "adc_valid", "output_enabled")
    ]


def _integer(value, maximum=0xFFFFFFFF):
    if not isinstance(value, int) or not 0 <= value <= maximum:
        raise ValueError(f"integer must be 0..{maximum}")
    return value


def _native_config(value, native):
    result = native()
    for name, field in native._fields_:
        item = 0 if name == "reserved" else getattr(value, name)
        setattr(result, name, _integer(item, (1 << (C.sizeof(field) * 8)) - 1))
    return result


@dataclass
class SpiConfig:
    data_bits: int = 8
    sclk_hz: int = 1000000
    timeout_ms: int = 1000
    role: int = 0
    cpol: int = 0
    cpha: int = 0
    lsb_first: bool = False
    io_mode: int = 0
    prefer_dma: bool = True
    cs_active_high: bool = False


@dataclass
class I2cConfig:
    bus_hz: int = 100000
    slave_addr: int = 0x30
    timeout_ms: int = 1000
    role: int = 0
    mode: int = 0
    addr_10bit: bool = False
    slave_mode: int = 0
    reg_addr_16bit: bool = False
    data_16bit: bool = False
    data_big_endian: bool = False


def _load(library=None):
    filename = "si104_sdk.dll" if os.name == "nt" else "libsi104_sdk.so"
    bundled = Path(__file__).parent / "_native" / filename
    name = (
        library
        or os.environ.get("SI104_SDK_LIBRARY")
        or (bundled if bundled.is_file() else None)
        or ctypes.util.find_library("si104_sdk")
    )
    if not name:
        raise RuntimeError(
            "native SDK missing; set SI104_SDK_LIBRARY to its DLL/SO path"
        )
    lib = C.CDLL(str(name))
    u32, ptr, bp = C.c_uint32, C.c_void_p, C.POINTER(C.c_uint8)
    signatures = {
        "si104_abi_version": (u32, []),
        "si104_last_error": (C.POINTER(_Error), []),
        "si104_enumerate": (
            C.c_int,
            [C.POINTER(_UsbInfo), C.c_size_t, C.POINTER(C.c_size_t)],
        ),
        "si104_open": (C.c_int, [C.c_char_p, u32, u32, C.POINTER(ptr)]),
        "si104_close": (None, [ptr]),
        "si104_set_usb_timeout": (C.c_int, [ptr, u32]),
        "si104_get_info": (C.c_int, [ptr, u32, C.POINTER(_Info)]),
        "si104_request": (C.c_int, [ptr, u32, C.c_uint8, bp, u32, bp, C.POINTER(u32)]),
        "si104_spi_configure": (C.c_int, [ptr, C.POINTER(_SpiConfig)]),
        "si104_spi_transfer": (C.c_int, [ptr, bp, u32, bp, u32, u32]),
        "si104_spi_tx_words": (C.c_int, [ptr, C.POINTER(u32), u32, u32]),
        "si104_i2c_configure": (C.c_int, [ptr, u32, C.POINTER(_I2cConfig)]),
        "si104_i2c_transfer": (
            C.c_int,
            [ptr, u32, u32, bp, u32, bp, u32, u32, C.POINTER(_Vcc)],
        ),
        "si104_i2c_read_buffer": (
            C.c_int,
            [ptr, u32, C.c_uint8, u32, bp, C.POINTER(u32)],
        ),
        "si104_i2c_write_buffer": (C.c_int, [ptr, u32, C.c_uint8, u32, bp, u32]),
    }
    for name, (result, args) in signatures.items():
        fn = getattr(lib, name)
        fn.restype, fn.argtypes = result, args
    if lib.si104_abi_version() >> 16 != 1:
        raise RuntimeError("incompatible native SDK ABI; expected 1.x")
    return lib


def _check(lib, code):
    if code:
        raise Error(lib.si104_last_error().contents)


def _data(data):
    value = bytes(data)
    _integer(len(value))
    return (C.c_uint8 * len(value)).from_buffer_copy(value)


class Device:
    ALL_INTERFACES = 31
    SPI_ONLY = 16

    def __init__(
        self, serial=None, interfaces=ALL_INTERFACES, usb_timeout_ms=3000, library=None
    ):
        self._lock = threading.RLock()
        self._lib, self._handle = _load(library), C.c_void_p()
        if serial is not None and (not isinstance(serial, str) or "\0" in serial):
            raise ValueError("serial must be a string without NUL")
        _check(
            self._lib,
            self._lib.si104_open(
                serial.encode("ascii") if serial else None,
                _integer(interfaces),
                _integer(usb_timeout_ms),
                C.byref(self._handle),
            ),
        )
        self._finalizer = weakref.finalize(self, self._lib.si104_close, self._handle)
        self.last_i2c_vcc = None

    @staticmethod
    def enumerate(library=None):
        lib = _load(library)
        count = C.c_size_t()
        rc = lib.si104_enumerate(None, 0, C.byref(count))
        if rc != -9:
            _check(lib, rc)
        for _ in range(3):
            items = (_UsbInfo * count.value)()
            rc = lib.si104_enumerate(items, len(items), C.byref(count))
            if rc == -9:
                continue
            _check(lib, rc)
            return [
                {
                    "vid": d.vid,
                    "pid": d.pid,
                    "bus": d.bus,
                    "address": d.address,
                    "serial": d.serial.decode("ascii"),
                }
                for d in items[: count.value]
            ]
        raise RuntimeError("USB device list keeps changing")

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.close()

    def __copy__(self):
        raise TypeError("Device owns a USB handle and cannot be copied")

    def __deepcopy__(self, memo):
        return self.__copy__()

    def close(self):
        with self._lock:
            self._finalizer()
            self._handle = C.c_void_p()

    def _call(self, name, *args):
        with self._lock:
            if not self._handle:
                raise RuntimeError("device is closed")
            _check(self._lib, getattr(self._lib, name)(self._handle, *args))

    def set_usb_timeout(self, ms):
        self._call("si104_set_usb_timeout", _integer(ms))

    def info(self, interface=4):
        value = _Info()
        self._call("si104_get_info", _integer(interface), C.byref(value))
        return {
            "model": value.model,
            "firmware_version": value.firmware_version,
            "uuid": bytes(value.uuid).hex(),
            "serial": value.serial.decode("ascii"),
        }

    def request(self, interface, command, payload=b""):
        payload = _data(payload)
        reply, size = (C.c_uint8 * 512)(), C.c_uint32(512)
        self._call(
            "si104_request",
            _integer(interface),
            _integer(command, 255),
            payload,
            len(payload),
            reply,
            C.byref(size),
        )
        return bytes(reply[: size.value])

    def ping(self, interface=4):
        return self.request(interface, 1)

    def version(self, interface=4):
        return self.request(interface, 2)

    def status(self, interface=4):
        return self.request(interface, 3)

    def runtime(self, interface=4):
        data = self.request(interface, 4)
        if len(data) % 4:
            raise RuntimeError("invalid runtime response length")
        return struct.unpack("<" + "I" * (len(data) // 4), data)

    def capabilities(self, interface=4):
        names = (
            "major",
            "minor",
            "kind",
            "channels",
            "features",
            "role_mask",
            "io_mode_mask",
            "data_bits_mask",
        )
        return dict(zip(names, struct.unpack("<BBBBIIII", self.request(interface, 6))))

    def limits(self, interface=4):
        names = (
            "payload_max",
            "tx_max",
            "rx_max",
            "reg_write_max",
            "mailbox_max",
            "staged_bytes_max",
            "staged_words_max",
            "chunk_max",
            "hz_min",
            "hz_max",
            "timeout_min_ms",
            "timeout_max_ms",
        )
        return dict(zip(names, struct.unpack("<8HIIHH", self.request(interface, 7))))

    def spi_configure(self, config: SpiConfig):
        self._call("si104_spi_configure", C.byref(_native_config(config, _SpiConfig)))

    def spi_transfer(self, tx=b"", rx_size=0, flags=1):
        tx, rx = _data(tx), (C.c_uint8 * _integer(rx_size, 512))()
        self._call("si104_spi_transfer", tx, len(tx), rx, len(rx), _integer(flags))
        return bytes(rx)

    def spi_tx_words(self, words, flags=1):
        words = list(islice(iter(words), 1025))
        if not 1 <= len(words) <= 1024:
            raise ValueError("SPI words must contain 1..1024 values")
        packed = (C.c_uint32 * len(words))(*(_integer(w) for w in words))
        self._call("si104_spi_tx_words", packed, len(packed), _integer(flags))

    def spi_abort(self):
        self.request(4, 0x22)

    def spi_tx_status(self):
        return self.request(4, 0x26)

    def i2c_configure(self, channel, config: I2cConfig):
        self._call(
            "si104_i2c_configure",
            _integer(channel),
            C.byref(_native_config(config, _I2cConfig)),
        )

    def i2c_transfer(self, channel, address, tx=b"", rx_size=0, monitor_vcc=False):
        tx, rx, vcc = _data(tx), (C.c_uint8 * _integer(rx_size, 512))(), _Vcc()
        self._call(
            "si104_i2c_transfer",
            _integer(channel),
            _integer(address),
            tx,
            len(tx),
            rx,
            len(rx),
            _integer(monitor_vcc, 1),
            C.byref(vcc),
        )
        self.last_i2c_vcc = (
            {name: getattr(vcc, name) for name, _ in vcc._fields_}
            if monitor_vcc
            else None
        )
        return bytes(rx)

    def i2c_read_buffer(self, channel, command, size, offset=0):
        data = (C.c_uint8 * _integer(size, 512))()
        actual = C.c_uint32(size)
        self._call(
            "si104_i2c_read_buffer",
            _integer(channel),
            _integer(command, 255),
            _integer(offset),
            data,
            C.byref(actual),
        )
        return bytes(data[: actual.value])

    def i2c_write_buffer(self, channel, command, data, offset=0):
        data = _data(data)
        self._call(
            "si104_i2c_write_buffer",
            _integer(channel),
            _integer(command, 255),
            _integer(offset),
            data,
            len(data),
        )

    def i2c_slave_read(self, channel, size):
        return self.i2c_read_buffer(channel, 0x12, size)

    def i2c_slave_write(self, channel, data):
        self.i2c_write_buffer(channel, 0x13, data)

    def i2c_mailbox_pop(self, channel, size=512):
        return self.i2c_read_buffer(channel, 0x17, size)

    def i2c_mailbox_push(self, channel, data):
        self.i2c_write_buffer(channel, 0x16, data)

    def i2c_reg_read(self, channel, offset, size):
        return self.i2c_read_buffer(channel, 0x19, size, offset)

    def i2c_reg_write(self, channel, offset, data):
        self.i2c_write_buffer(channel, 0x18, data, offset)

    def i2c_reg_reply(self, channel, offset, size):
        return self.i2c_read_buffer(channel, 0x1A, size, offset)

    def i2c_abort(self, channel):
        self.request(channel, 0x14)

    def i2c_reset(self, channel):
        self.request(channel, 0x15)


__all__ = ["Device", "SpiConfig", "I2cConfig", "Error"]
