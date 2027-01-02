#include <winsock2.h>
#include <windows.h>
#include <ws2tcpip.h>
#include <iphlpapi.h>
#include <initguid.h>
#include <fwpmu.h>

// The filtering engine removes the entire session on handle or process exit.
extern "C" DWORD vpn_guard_open(HANDLE *out, UINT32 endpoint, UINT32 engine) {
    NET_LUID luid{};
    DWORD err = ConvertInterfaceAliasToLuid(engine == 1 ? L"Zapret2Tunnel" : engine == 2 ? L"Zapret2Xray" : L"Zapret2Proxy", &luid);
    if (err) return err;
    FWPM_SESSION0 session{};
    session.flags = FWPM_SESSION_FLAG_DYNAMIC;
    HANDLE h{};
    err = FwpmEngineOpen0(nullptr, RPC_C_AUTHN_WINNT, nullptr, &session, &h);
    if (err) return err;
    err = FwpmTransactionBegin0(h, 0);
    for (int i = 0; !err && i < (endpoint ? 2 : 4); ++i) {
        bool v6 = i % 2;
        FWPM_FILTER0 f{};
        f.displayData.name = const_cast<wchar_t*>(L"Zapret2 VPN session");
        f.layerKey = v6 ? FWPM_LAYER_ALE_AUTH_CONNECT_V6 : FWPM_LAYER_ALE_AUTH_CONNECT_V4;
        f.subLayerKey = FWPM_SUBLAYER_UNIVERSAL;
        f.action.type = FWP_ACTION_BLOCK;
        FWPM_FILTER_CONDITION0 c[3]{};
        f.filterCondition = c;
        f.numFilterConditions = 2;
        c[0].fieldKey = FWPM_CONDITION_IP_LOCAL_INTERFACE;
        c[0].matchType = FWP_MATCH_NOT_EQUAL;
        c[0].conditionValue.type = FWP_UINT64;
        c[0].conditionValue.uint64 = &luid.Value;
        c[1].fieldKey = FWPM_CONDITION_FLAGS;
        c[1].matchType = FWP_MATCH_FLAGS_NONE_SET;
        c[1].conditionValue.type = FWP_UINT32;
        c[1].conditionValue.uint32 = FWP_CONDITION_FLAG_IS_LOOPBACK;
        if (!endpoint) {
            ++f.numFilterConditions;
            c[2].fieldKey = FWPM_CONDITION_IP_REMOTE_PORT;
            c[2].matchType = FWP_MATCH_EQUAL;
            c[2].conditionValue.type = FWP_UINT16;
            c[2].conditionValue.uint16 = i < 2 ? 53 : 853;
        } else if (!v6) {
            ++f.numFilterConditions;
            c[2].fieldKey = FWPM_CONDITION_IP_REMOTE_ADDRESS;
            c[2].matchType = FWP_MATCH_NOT_EQUAL;
            c[2].conditionValue.type = FWP_UINT32;
            c[2].conditionValue.uint32 = endpoint;
        }
        err = FwpmFilterAdd0(h, &f, nullptr, nullptr);
    }
    if (!err) err = FwpmTransactionCommit0(h);
    if (err) {
        FwpmTransactionAbort0(h);
        FwpmEngineClose0(h);
    } else *out = h;
    return err;
}
extern "C" void vpn_guard_close(HANDLE h) { FwpmEngineClose0(h); }

// Resolve the exact built-in TUN adapter, rather than trusting a stored index.
extern "C" DWORD vpn_coexist_interface_index(UINT32 *index) {
    if (!index) return ERROR_INVALID_PARAMETER;
    NET_LUID luid{};
    DWORD err = ConvertInterfaceAliasToLuid(L"Zapret2Tunnel", &luid);
    if (err) return err;
    NET_IFINDEX actual = 0;
    err = ConvertInterfaceLuidToIndex(&luid, &actual);
    if (!err) *index = static_cast<UINT32>(actual);
    return err;
}
