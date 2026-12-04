#ifdef _WIN32
#define NOMINMAX
#endif
#include "internal.hpp"
#include "libusb.h"
#include <algorithm>
#include <cstdlib>
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
extern "C" IMAGE_DOS_HEADER __ImageBase;
#else
#include <dlfcn.h>
#endif
namespace si104_impl {
namespace {
struct Library {
#ifdef _WIN32
    HMODULE handle = nullptr;
    Library() {
        wchar_t path[32768];
        auto length = GetEnvironmentVariableW(L"SI104_LIBUSB", path, 32768);
        require(length < 32768, "SI104_LIBUSB path too long");
        if (length)
            handle = LoadLibraryW(path);
        else {
            wchar_t own[32768];
            auto n = GetModuleFileNameW(reinterpret_cast<HMODULE>(&__ImageBase), own, 32768);
            if (n && n < 32768) {
                std::wstring sibling(own, n);
                auto pos = sibling.find_last_of(L"/\\");
                if (pos != std::wstring::npos) {
                    sibling.resize(pos + 1);
                    sibling += L"libusb-1.0.dll";
                    handle = LoadLibraryW(sibling.c_str());
                }
            }
            if (!handle)
                handle = LoadLibraryW(L"libusb-1.0.dll");
        }
        if (!handle)
            throw Failure(
                SI104_IO,
                "cannot load libusb-1.0.dll; place it beside si104_sdk.dll or set SI104_LIBUSB",
                int(GetLastError()));
    }
    ~Library() {
        if (handle)
            FreeLibrary(handle);
    }
    void *symbol(const char *name) {
        return reinterpret_cast<void *>(GetProcAddress(handle, name));
    }
#else
    void *handle = nullptr;
    Library() {
        auto path = std::getenv("SI104_LIBUSB");
        handle = dlopen(path && *path ? path : "libusb-1.0.so.0", RTLD_NOW | RTLD_LOCAL);
        if (!handle)
            throw Failure(SI104_IO, std::string("cannot load libusb: ") + dlerror());
    }
    ~Library() {
        if (handle)
            dlclose(handle);
    }
    void *symbol(const char *name) { return dlsym(handle, name); }
#endif
};
struct Api {
    Library library;
#define USB_API(name)                                                                              \
    decltype(&libusb_##name) name =                                                                \
        reinterpret_cast<decltype(&libusb_##name)>(load("libusb_" #name))
    void *load(const char *name) {
        auto p = library.symbol(name);
        if (!p)
            throw Failure(SI104_IO, std::string("libusb missing symbol: ") + name);
        return p;
    }
    USB_API(init);
    USB_API(exit);
    USB_API(get_device_list);
    USB_API(free_device_list);
    USB_API(get_device_descriptor);
    USB_API(open);
    USB_API(close);
    USB_API(get_string_descriptor_ascii);
    USB_API(get_configuration);
    USB_API(set_configuration);
    USB_API(claim_interface);
    USB_API(release_interface);
    USB_API(get_active_config_descriptor);
    USB_API(free_config_descriptor);
    USB_API(bulk_transfer);
    USB_API(get_bus_number);
    USB_API(get_device_address);
    USB_API(error_name);
#undef USB_API
    void check(int rc, const char *operation) {
        if (rc >= 0)
            return;
        int code = rc == LIBUSB_ERROR_TIMEOUT         ? SI104_TIMEOUT
                   : rc == LIBUSB_ERROR_NO_DEVICE     ? SI104_DISCONNECTED
                   : rc == LIBUSB_ERROR_BUSY          ? SI104_BUSY
                   : rc == LIBUSB_ERROR_NOT_SUPPORTED ? SI104_UNSUPPORTED
                                                      : SI104_IO;
        throw Failure(code, std::string(operation) + ": " + error_name(rc), rc);
    }
};
Api &api() {
    static Api instance;
    return instance;
}
struct Context {
    libusb_context *value = nullptr;
    Context() { api().check(api().init(&value), "libusb_init"); }
    ~Context() {
        if (value)
            api().exit(value);
    }
};
struct List {
    libusb_device **value = nullptr;
    explicit List(libusb_context *context) {
        auto n = api().get_device_list(context, &value);
        if (n < 0)
            api().check(int(n), "USB enumeration");
    }
    ~List() {
        if (value)
            api().free_device_list(value, 1);
    }
};
struct Handle {
    libusb_device_handle *value = nullptr;
    ~Handle() {
        if (value)
            api().close(value);
    }
};
std::string serial(libusb_device_handle *handle, const libusb_device_descriptor &descriptor) {
    if (!descriptor.iSerialNumber)
        return {};
    unsigned char text[256];
    auto n =
        api().get_string_descriptor_ascii(handle, descriptor.iSerialNumber, text, sizeof(text));
    api().check(n, "read USB serial");
    return std::string(reinterpret_cast<char *>(text), size_t(n));
}
bool matches(libusb_device *device, libusb_device_descriptor &descriptor) {
    api().check(api().get_device_descriptor(device, &descriptor), "read USB descriptor");
    return descriptor.idVendor == 0x34b7 && descriptor.idProduct == 0xe481;
}
class UsbTransport final : public Transport {
    Context context;
    Handle handle;
    uint32_t claimed = 0;
    std::array<unsigned, 5> packets{};

  public:
    ~UsbTransport() override {
        for (unsigned i = 0; i < 5; ++i)
            if (claimed & (1U << i))
                api().release_interface(handle.value, int(i));
    }
    void connect(const char *wanted, uint32_t mask) {
        List devices(context.value);
        libusb_device *selected = nullptr;
        unsigned candidates = 0;
        int probe_error = 0;
        for (size_t i = 0; devices.value[i]; ++i) {
            libusb_device_descriptor descriptor{};
            if (!matches(devices.value[i], descriptor))
                continue;
            if (wanted && *wanted) {
                Handle probe;
                auto rc = api().open(devices.value[i], &probe.value);
                if (rc < 0) {
                    probe_error = rc;
                    continue;
                }
                if (serial(probe.value, descriptor) != wanted)
                    continue;
            }
            selected = devices.value[i];
            ++candidates;
        }
        if (!candidates && probe_error)
            api().check(probe_error, "read SI104 serial (check USB access permissions)");
        if (!candidates)
            throw Failure(SI104_NOT_FOUND,
                          "SI104 not found (check serial, connection and USB access permissions)");
        if (candidates != 1)
            throw Failure(SI104_AMBIGUOUS, "multiple SI104 devices; select a unique serial");
        api().check(api().open(selected, &handle.value), "open SI104");
        int configuration = 0;
        api().check(api().get_configuration(handle.value, &configuration), "get USB configuration");
        if (!configuration)
            api().check(api().set_configuration(handle.value, 1), "select USB configuration");
        else if (configuration != 1)
            throw Failure(SI104_UNSUPPORTED, "unexpected USB configuration");
        libusb_config_descriptor *raw = nullptr;
        api().check(api().get_active_config_descriptor(selected, &raw),
                    "read active USB configuration");
        std::unique_ptr<libusb_config_descriptor, decltype(api().free_config_descriptor)> cfg(
            raw, api().free_config_descriptor);
        for (unsigned i = 0; i < 5; ++i)
            if (mask & (1U << i)) {
                bool found = false;
                for (unsigned j = 0; j < cfg->bNumInterfaces; ++j) {
                    auto &iface = cfg->interface[j];
                    for (int k = 0; k < iface.num_altsetting; ++k) {
                        auto &alt = iface.altsetting[k];
                        if (alt.bInterfaceNumber != i || alt.bAlternateSetting)
                            continue;
                        require(alt.bInterfaceClass == 0xff &&
                                    alt.bInterfaceSubClass == (i == 4 ? 2 : 1) &&
                                    alt.bInterfaceProtocol == 4,
                                "unexpected SI104 USB interface identity");
                        unsigned in_packet = 0, out_packet = 0;
                        for (unsigned e = 0; e < alt.bNumEndpoints; ++e) {
                            const auto &ep = alt.endpoint[e];
                            if ((ep.bmAttributes & 3) != 2)
                                continue;
                            if (ep.bEndpointAddress == i + 1)
                                out_packet = ep.wMaxPacketSize & 0x7ff;
                            if (ep.bEndpointAddress == uint8_t(0x81 + i))
                                in_packet = ep.wMaxPacketSize & 0x7ff;
                        }
                        require((out_packet == 64 || out_packet == 512) && in_packet == out_packet,
                                "unexpected SI104 bulk endpoint layout");
                        packets[i] = out_packet;
                        found = true;
                    }
                }
                require(found, "requested SI104 interface missing");
                api().check(api().claim_interface(handle.value, int(i)),
                            "claim SI104 interface (stop any kernel/host owner first)");
                claimed |= 1U << i;
            }
    }
    unsigned max_packet(uint32_t i) const override { return packets[i]; }
    void write(uint32_t i, const Bytes &data, unsigned timeout) override {
        int actual = 0;
        auto *p = data.empty() ? nullptr : const_cast<uint8_t *>(data.data());
        api().check(api().bulk_transfer(handle.value, uint8_t(i + 1), p, int(data.size()), &actual,
                                        timeout),
                    "USB bulk OUT");
        if (actual != int(data.size()))
            throw Failure(SI104_IO, "short USB bulk OUT");
    }
    Bytes read(uint32_t i, unsigned timeout) override {
        Bytes data(524);
        int actual = 0;
        api().check(api().bulk_transfer(handle.value, uint8_t(0x81 + i), data.data(),
                                        int(data.size()), &actual, timeout),
                    "USB bulk IN");
        if (actual < 0 || actual > 524)
            throw Failure(SI104_PROTOCOL, "invalid USB read count");
        data.resize(size_t(actual));
        return data;
    }
};
} // namespace
std::vector<si104_usb_info> enumerate_usb() {
    Context context;
    List devices(context.value);
    std::vector<si104_usb_info> result;
    for (size_t i = 0; devices.value[i]; ++i) {
        libusb_device_descriptor descriptor{};
        if (!matches(devices.value[i], descriptor))
            continue;
        si104_usb_info info{};
        info.vid = descriptor.idVendor;
        info.pid = descriptor.idProduct;
        info.bus = api().get_bus_number(devices.value[i]);
        info.address = api().get_device_address(devices.value[i]);
        Handle h;
        if (api().open(devices.value[i], &h.value) >= 0) {
            try {
                auto text = serial(h.value, descriptor);
                auto count = std::min(text.size(), sizeof(info.serial) - 1);
                std::memcpy(info.serial, text.data(), count);
            } catch (const Failure &) {
            }
        }
        result.push_back(info);
    }
    return result;
}
std::unique_ptr<Transport> open_usb(const char *serial, uint32_t mask) {
    auto t = std::make_unique<UsbTransport>();
    t->connect(serial, mask);
    return t;
}
} // namespace si104_impl
