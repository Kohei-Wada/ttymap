-- RFC 1321 MD5 in pure Lua 5.4 (geohash is the only consumer, so no Rust crypto surface).

local M = {}

local S = {
     7, 12, 17, 22,  7, 12, 17, 22,  7, 12, 17, 22,  7, 12, 17, 22,
     5,  9, 14, 20,  5,  9, 14, 20,  5,  9, 14, 20,  5,  9, 14, 20,
     4, 11, 16, 23,  4, 11, 16, 23,  4, 11, 16, 23,  4, 11, 16, 23,
     6, 10, 15, 21,  6, 10, 15, 21,  6, 10, 15, 21,  6, 10, 15, 21,
}

local T = {}
for i = 1, 64 do
    T[i] = math.floor(math.abs(math.sin(i)) * 4294967296) & 0xffffffff
end

local function leftrotate(x, n)
    return ((x << n) | (x >> (32 - n))) & 0xffffffff
end

function M.hex(input)
    local len = #input
    local data = input
        .. "\x80"
        .. string.rep("\0", (55 - len) % 64)
        .. string.pack("<I8", len * 8)

    local a0, b0, c0, d0 = 0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476

    for off = 1, #data, 64 do
        local W = { string.unpack("<I4I4I4I4I4I4I4I4I4I4I4I4I4I4I4I4", data, off) }
        local a, b, c, d = a0, b0, c0, d0
        for i = 1, 64 do
            local f, g
            if i <= 16 then
                f = (b & c) | (~b & d)
                g = i
            elseif i <= 32 then
                f = (d & b) | (~d & c)
                g = (5 * (i - 1) + 1) % 16 + 1
            elseif i <= 48 then
                f = b ~ c ~ d
                g = (3 * (i - 1) + 5) % 16 + 1
            else
                f = c ~ (b | ~d)
                g = (7 * (i - 1)) % 16 + 1
            end
            f = (f + a + T[i] + W[g]) & 0xffffffff
            a, d, c, b = d, c, b, (b + leftrotate(f, S[i])) & 0xffffffff
        end
        a0 = (a0 + a) & 0xffffffff
        b0 = (b0 + b) & 0xffffffff
        c0 = (c0 + c) & 0xffffffff
        d0 = (d0 + d) & 0xffffffff
    end

    local raw = string.pack("<I4I4I4I4", a0, b0, c0, d0)
    return (raw:gsub(".", function(ch) return string.format("%02x", ch:byte()) end))
end

return M
