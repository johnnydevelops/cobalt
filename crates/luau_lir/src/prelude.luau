local SCR: buffer = buffer.create(8)
-- coroutines that are the program's own threads (a POSIX kernel's), each with the function that
-- lets the program's other threads run: code that must wait inside one calls it instead of
-- yielding to the host
local CO_THREADS: { [thread]: () -> () } = setmetatable({}, { __mode = "k" }) :: any
local function f32(x: number): number
	buffer.writef32(SCR, 0, x)
	return buffer.readf32(SCR, 0)
end
local function imul32(a: number, b: number): number
	a = a % 0x100000000
	b = b % 0x100000000
	local al = a % 65536
	local bl = b % 65536
	return (al * bl + ((((a - al) / 65536) * bl + al * ((b - bl) / 65536)) % 65536) * 65536) % 0x100000000
end
local function imul32f(a: number, b: number): number
	local p = a * b
	if p < 9007199254740992 then return bit32.bor(p, 0) end
	return bit32.bor(bit32.band(a, 0xFFFF) * b + bit32.band(bit32.rshift(a, 16) * bit32.band(b, 0xFFFF), 0xFFFF) * 0x10000, 0)
end
local function trunc(x: number): number
	if x >= 0 then return math.floor(x) else return math.ceil(x) end
end
local function idivt(a: number, b: number): number
	local q = a / b
	if q >= 0 then return math.floor(q) else return math.ceil(q) end
end
local function ftoi(x: number, lo: number, hi: number): number
	if x ~= x then return 0 end
	if x >= 0 then x = math.floor(x) else x = math.ceil(x) end
	if x < lo then return lo elseif x > hi then return hi else return x end
end
local function popcnt(x: number): number
	x = x - bit32.band(bit32.rshift(x, 1), 0x55555555)
	x = bit32.band(x, 0x33333333) + bit32.band(bit32.rshift(x, 2), 0x33333333)
	x = bit32.band(x + bit32.rshift(x, 4), 0x0F0F0F0F)
	return bit32.rshift(imul32(x, 0x01010101), 24)
end
local function oob(len: number, idx: number, file: string, line: number, col: number)
	error(string.format("index out of bounds: the len is %d but the index is %d at %s:%d:%d", len, idx, file, line, col), 0)
end
local function trap(msg: string, file: string, line: number, col: number)
	error(string.format("%s at %s:%d:%d", msg, file, line, col), 0)
end
local function unreachable()
	error("entered unreachable code", 0)
end
local function bitrev32(x: number): number
	local r = 0
	for _ = 1, 32 do
		r = r * 2 + bit32.band(x, 1)
		x = bit32.rshift(x, 1)
	end
	return r
end
local function roundaway(x: number): number
	-- round half away from zero, exact for all doubles
	local t = trunc(x)
	if math.abs(x - t) >= 0.5 then
		if x > 0 then return t + 1 else return t - 1 end
	end
	return t
end
local function fmin(a: number, b: number): number
	if a ~= a then return b elseif b ~= b then return a elseif a < b then return a else return b end
end
local function fmax(a: number, b: number): number
	if a ~= a then return b elseif b ~= b then return a elseif a > b then return a else return b end
end
local function copysign(a: number, b: number): number
	local neg = b < 0 or (b == 0 and 1 / b < 0)
	a = math.abs(a)
	if neg then return -a else return a end
end
local function memcmp(a: number, b: number, n: number): number
	-- four bytes at a time up to the first word that differs
	local i = 0
	while i + 4 <= n and buffer.readu32(MEM, a + i) == buffer.readu32(MEM, b + i) do
		i += 4
	end
	while i < n do
		local x = buffer.readu8(MEM, a + i)
		local y = buffer.readu8(MEM, b + i)
		if x ~= y then
			if x < y then return -1 else return 1 end
		end
		i += 1
	end
	return 0
end
local function rt_strlen(p: number): number
	-- four bytes at a time up to the word with the terminator (w - 0x01010101 & ~w & 0x80808080
	-- is nonzero exactly when a byte of w is zero), within the buffer
	local n = 0
	local last = buffer.len(MEM) - 4 - p
	while n <= last do
		local w = buffer.readu32(MEM, p + n)
		if bit32.band(w - 0x01010101, bit32.bnot(w), 0x80808080) ~= 0 then break end
		n += 4
	end
	while buffer.readu8(MEM, p + n) ~= 0 do
		n += 1
	end
	return n
end

-- 64-bit integers as (lo, hi) pairs of u32
local function add64(al: number, ah: number, bl: number, bh: number): (number, number)
	local lo = al + bl
	local c = 0
	if lo >= 0x100000000 then lo -= 0x100000000; c = 1 end
	return lo, (ah + bh + c) % 0x100000000
end
local function sub64(al: number, ah: number, bl: number, bh: number): (number, number)
	local lo = al - bl
	local b = 0
	if lo < 0 then lo += 0x100000000; b = 1 end
	return lo, (ah - bh - b) % 0x100000000
end
local function neg64(lo: number, hi: number): (number, number)
	return sub64(0, 0, lo, hi)
end
-- full 64-bit product of two u32 values
local function mulu32(a: number, b: number): (number, number)
	local a0 = a % 65536
	local a1 = (a - a0) / 65536
	local b0 = b % 65536
	local b1 = (b - b0) / 65536
	local mid = a0 * b1 + a1 * b0
	local midlo = mid % 65536
	local lofull = a0 * b0 + midlo * 65536
	local lo = lofull % 0x100000000
	local carry = (lofull - lo) / 0x100000000
	local hi = a1 * b1 + (mid - midlo) / 65536 + carry
	return lo, hi
end
local function mul64(al: number, ah: number, bl: number, bh: number): (number, number)
	local lo, hi = mulu32(al, bl)
	-- plus the low halves of al * bh and ah * bl, in 16-bit parts (every term below 2^48)
	local a0 = al % 65536
	local b0 = bl % 65536
	return lo, (hi + a0 * bh + (al - a0) * (bh % 65536) + b0 * ah + (bl - b0) * (ah % 65536)) % 0x100000000
end
local function shl64(lo: number, hi: number, n: number): (number, number)
	if n == 0 then return lo, hi end
	if n >= 32 then return 0, bit32.lshift(lo, n - 32) end
	return bit32.lshift(lo, n), bit32.bor(bit32.lshift(hi, n), bit32.rshift(lo, 32 - n))
end
local function shr64(lo: number, hi: number, n: number): (number, number)
	if n == 0 then return lo, hi end
	if n >= 32 then return bit32.rshift(hi, n - 32), 0 end
	return bit32.bor(bit32.rshift(lo, n), bit32.lshift(hi, 32 - n)), bit32.rshift(hi, n)
end
local function sar64(lo: number, hi: number, n: number): (number, number)
	if n == 0 then return lo, hi end
	if n >= 32 then return bit32.arshift(hi, n - 32), bit32.arshift(hi, 31) end
	return bit32.bor(bit32.rshift(lo, n), bit32.lshift(hi, 32 - n)), bit32.arshift(hi, n)
end
local function rotl64(lo: number, hi: number, n: number): (number, number)
	n = n % 64
	local al, ah = shl64(lo, hi, n)
	local bl, bh = shr64(lo, hi, (64 - n) % 64)
	if n == 0 then return lo, hi end
	return bit32.bor(al, bl), bit32.bor(ah, bh)
end
local function rotr64(lo: number, hi: number, n: number): (number, number)
	return rotl64(lo, hi, (64 - n % 64) % 64)
end
local function lt64u(al: number, ah: number, bl: number, bh: number): boolean
	return ah < bh or (ah == bh and al < bl)
end
local function udivmod64(al: number, ah: number, bl: number, bh: number): (number, number, number, number)
	if bh == 0 then
		if ah == 0 then
			local q = al // bl
			return q, 0, al - q * bl, 0
		end
		-- a 32-bit divisor: long division in 16-bit digits, each step exact in doubles
		local qh = ah // bl
		local t = (ah - qh * bl) * 65536 + al // 65536
		local q1 = t // bl
		t = (t - q1 * bl) * 65536 + al % 65536
		local q0 = t // bl
		return q1 * 65536 + q0, qh, t - q0 * bl, 0
	end
	-- a divisor of 33 bits or more: the quotient fits in 32 bits, and its estimate in doubles
	-- is off by at most one; the remainder, computed exactly, corrects it
	local q = (ah * 0x100000000 + al) // (bh * 0x100000000 + bl)
	local pl, ph = mulu32(q, bl)
	local rl = al - pl
	local rh = ah - ph - q * bh
	if rl < 0 then rl += 0x100000000; rh -= 1 end
	while rh < 0 do
		q -= 1
		rl += bl
		rh += bh
		if rl >= 0x100000000 then rl -= 0x100000000; rh += 1 end
	end
	while rh > bh or (rh == bh and rl >= bl) do
		q += 1
		rl -= bl
		rh -= bh
		if rl < 0 then rl += 0x100000000; rh -= 1 end
	end
	return q, 0, rl, rh
end
local function udiv64(al: number, ah: number, bl: number, bh: number): (number, number)
	local ql, qh = udivmod64(al, ah, bl, bh)
	return ql, qh
end
local function urem64(al: number, ah: number, bl: number, bh: number): (number, number)
	local _, _, rl, rh = udivmod64(al, ah, bl, bh)
	return rl, rh
end
local function idiv64(al: number, ah: number, bl: number, bh: number): (number, number)
	local na = ah >= 0x80000000
	local nb = bh >= 0x80000000
	if na then al, ah = neg64(al, ah) end
	if nb then bl, bh = neg64(bl, bh) end
	local ql, qh = udivmod64(al, ah, bl, bh)
	if na ~= nb then return neg64(ql, qh) end
	return ql, qh
end
local function irem64(al: number, ah: number, bl: number, bh: number): (number, number)
	local na = ah >= 0x80000000
	if na then al, ah = neg64(al, ah) end
	if bh >= 0x80000000 then bl, bh = neg64(bl, bh) end
	local _, _, rl, rh = udivmod64(al, ah, bl, bh)
	if na then return neg64(rl, rh) end
	return rl, rh
end
local function addo64(al: number, ah: number, bl: number, bh: number, signed: boolean): (number, number, number)
	local lo, hi = add64(al, ah, bl, bh)
	local o
	if signed then
		local sa, sb, sr = ah >= 0x80000000, bh >= 0x80000000, hi >= 0x80000000
		o = sa == sb and sr ~= sa
	else
		o = lt64u(lo, hi, al, ah)
	end
	return lo, hi, if o then 1 else 0
end
local function subo64(al: number, ah: number, bl: number, bh: number, signed: boolean): (number, number, number)
	local lo, hi = sub64(al, ah, bl, bh)
	local o
	if signed then
		local sa, sb, sr = ah >= 0x80000000, bh >= 0x80000000, hi >= 0x80000000
		o = sa ~= sb and sr ~= sa
	else
		o = lt64u(al, ah, bl, bh)
	end
	return lo, hi, if o then 1 else 0
end
local function umulhi_ov(al: number, ah: number, bl: number, bh: number): boolean
	if ah ~= 0 and bh ~= 0 then return true end
	local _, h = mulu32(al, bl)
	local t = h + al * bh + ah * bl
	return t >= 0x100000000
end
local function mulo64(al: number, ah: number, bl: number, bh: number, signed: boolean): (number, number, number)
	local lo, hi = mul64(al, ah, bl, bh)
	local o
	if signed then
		local na, nb = ah >= 0x80000000, bh >= 0x80000000
		local xl, xh, yl, yh = al, ah, bl, bh
		if na then xl, xh = neg64(xl, xh) end
		if nb then yl, yh = neg64(yl, yh) end
		o = umulhi_ov(xl, xh, yl, yh)
		if not o then
			local _, mh = mul64(xl, xh, yl, yh)
			if na ~= nb then
				local ml, _ = mul64(xl, xh, yl, yh)
				o = mh > 0x80000000 or (mh == 0x80000000 and ml ~= 0)
			else
				o = mh >= 0x80000000
			end
		end
	else
		o = umulhi_ov(al, ah, bl, bh)
	end
	return lo, hi, if o then 1 else 0
end
local function u64tof(lo: number, hi: number): number
	return hi * 0x100000000 + lo
end
local function i64tof(lo: number, hi: number): number
	if hi >= 0x80000000 then hi -= 0x100000000 end
	return hi * 0x100000000 + lo
end
local function ftoi64(x: number): (number, number)
	if x ~= x then return 0, 0 end
	x = trunc(x)
	if x >= 9223372036854775807 then return 0xFFFFFFFF, 0x7FFFFFFF end
	if x <= -9223372036854775808 then return 0, 0x80000000 end
	local hi = math.floor(x / 0x100000000)
	local lo = x - hi * 0x100000000
	return lo, hi % 0x100000000
end
local function ftou64(x: number): (number, number)
	if x ~= x or x <= 0 then return 0, 0 end
	x = trunc(x)
	if x >= 18446744073709551615 then return 0xFFFFFFFF, 0xFFFFFFFF end
	local hi = math.floor(x / 0x100000000)
	return x - hi * 0x100000000, hi
end
local function popcnt64(lo: number, hi: number): number
	return popcnt(lo) + popcnt(hi)
end
local function clz64(lo: number, hi: number): number
	if hi ~= 0 then return bit32.countlz(hi) end
	return 32 + bit32.countlz(lo)
end
local function ctz64(lo: number, hi: number): number
	if lo ~= 0 then return bit32.countrz(lo) end
	return 32 + bit32.countrz(hi)
end

-- runtime imports (extern "C" fn __luau_NAME) and the std platform layer

-- heap: size classes with free lists, bump allocation, growable buffer. Blocks up to 4 MiB
-- come in 71 classes: 16 to 64 bytes in 8-byte steps, then four per power of two (80, 96,
-- 112, 128, 160, ...). A block is aligned to the largest power of two dividing its size (up
-- to 4096); an alignment its class can't give takes the power of two at least that large.
local HEAP_TOP: number = HEAP_BASE
local FREE: { number } = table.create(71, 0)
-- HEAP_CLS[i]: the class for blocks of up to 8 * i bytes (i <= 512); HEAP_CLS[512 + c]: the
-- size of class c
local HEAP_CLS: { number } = table.create(512 + 71, 0)
do
	local c, s = 0, 16
	while s <= 4194304 do
		c += 1
		HEAP_CLS[512 + c] = s
		s += if s < 64 then 8 else bit32.lshift(1, 29 - bit32.countlz(s))
	end
	c = 1
	for i = 1, 512 do
		while HEAP_CLS[512 + c] < i * 8 do c += 1 end
		HEAP_CLS[i] = c
	end
end
-- freed blocks too large for the size classes: start, size pairs
local LARGE: { number } = {}
local function heap_grow(need: number)
	local len = buffer.len(MEM)
	local newlen = math.max(need, len + len // 2)
	newlen = (newlen + 65535) // 65536 * 65536
	if newlen > 0x40000000 then
		newlen = math.max(need, 0x40000000)
		if newlen > 0x40000000 then error("out of memory (buffer limit)", 0) end
	end
	local nb = buffer.create(newlen)
	buffer.copy(nb, 0, MEM, 0, len)
	MEM = nb
end
-- Heaps (__cobalt_heap_*): heap 0 is the program's, which grows the buffer. Another heap
-- (a forked process's own) takes chunks from heap 0 for what it allocates, so that all of it
-- is in ranges that can be copied and swapped as a whole; its free lists are its own too.
-- The heap in use is per thread. A block freed in a heap other than its own goes back to
-- heap 0 if it is heap 0's, and is left alone if it is another heap's.
local HEAP_LIMIT: number = math.huge
local HEAP_CUR = 0
local HEAPS: { [number]: any } = {}
local HEAP_NEXT = 0
local ARENA_PAGE: { [number]: any } = {}
local ARENAS = 0
local function heap_save()
	local h = HEAPS[HEAP_CUR]
	h.top, h.limit, h.free, h.large = HEAP_TOP, HEAP_LIMIT, FREE, LARGE
end
local function heap_load(id: number)
	local h = HEAPS[id]
	HEAP_CUR = id
	HEAP_TOP, HEAP_LIMIT, FREE, LARGE = h.top, h.limit, h.free, h.large
end
local function rt_heap_set(id: number)
	if id ~= HEAP_CUR then
		heap_save()
		heap_load(id)
	end
end
local function rt_heap_get(): number
	return HEAP_CUR
end
-- a new chunk for the heap in use (not heap 0), with a block of size at its start
local function heap_chunk(size: number, align: number): number
	local h = HEAPS[HEAP_CUR]
	local n = math.max(262144, (size + align + 65535) // 65536 * 65536)
	local g = HEAPS[0]
	-- (chunks no heap holds any more: start, size pairs)
	local spare = g.spare
	local base
	for i = 1, #spare, 2 do
		if spare[i + 1] >= n then
			base, n = spare[i], spare[i + 1]
			table.remove(spare, i + 1)
			table.remove(spare, i)
			break
		end
	end
	if not base then
		base = (g.top + 65535) // 65536 * 65536
		if base + n > buffer.len(MEM) then heap_grow(base + n) end
		g.top = base + n
	end
	local e = base + n
	local ch = { base = base, size = n, refs = 1 }
	for pg = base // 65536, e // 65536 - 1 do
		ARENA_PAGE[pg] = ch
	end
	h.chunks[ch] = true
	table.insert(h.list, ch)
	local start = (base + align - 1) // align * align
	HEAP_TOP, HEAP_LIMIT = start + size, e
	return start
end
local function heap_bump(size: number, align: number): number
	local start = (HEAP_TOP + align - 1) // align * align
	local new = start + size
	if new > HEAP_LIMIT then return heap_chunk(size, align) end
	if new > buffer.len(MEM) then heap_grow(new) end
	HEAP_TOP = new
	return start
end
-- the class and block size for n bytes (1 <= n <= 4 MiB)
local function size_class(n: number): (number, number)
	local c: number
	if n <= 4096 then
		c = HEAP_CLS[(n + 7) // 8]
	else
		local e = 31 - bit32.countlz(n - 1)
		c = 4 * e - 20 + bit32.rshift(n - 1, e - 2)
	end
	return c, HEAP_CLS[512 + c]
end
-- the class and block size for an allocation (0 and size: a large block)
local function heap_class(size: number, align: number): (number, number)
	local n = if size > align then size else align
	if n > 4194304 then return 0, size end
	if n < 1 then n = 1 end
	local c, s = size_class(n)
	if align > 8 and bit32.band(s, -s) < align then
		return size_class(bit32.lshift(1, 32 - bit32.countlz(n - 1)))
	end
	return c, s
end
-- a block for an allocation, its class and its size
local function heap_alloc(size: number, align: number): (number, number, number)
	local c, s = heap_class(size, align)
	if c ~= 0 then
		if align > 4096 then return heap_bump(s, align), c, s end
		local head = FREE[c]
		if head ~= 0 then
			FREE[c] = buffer.readu32(MEM, head)
			return head, c, s
		end
		local a = bit32.band(s, -s)
		return heap_bump(s, if a < 4096 then a else 4096), c, s
	end
	-- large blocks: first fit among the freed ones, the rest handed back
	local a = math.max(align, 8)
	for i = 1, #LARGE, 2 do
		local s, sz = LARGE[i], LARGE[i + 1]
		local p = (s + a - 1) // a * a
		if p + size <= s + sz then
			local tail = (p + size + 7) // 8 * 8
			local rest = s + sz - tail
			if rest >= 1048576 then
				LARGE[i], LARGE[i + 1] = tail, rest
				return p, 0, size
			end
			table.remove(LARGE, i + 1)
			table.remove(LARGE, i)
			return p, 0, s + sz - p
		end
	end
	return heap_bump(size, a), 0, size
end
local function rt_alloc(size: number, align: number): number
	return (heap_alloc(size, align))
end
local function dealloc_in(p: number, size: number, align: number)
	local c = heap_class(size, align)
	if c ~= 0 then
		buffer.writeu32(MEM, p, FREE[c])
		FREE[c] = p
	else
		table.insert(LARGE, p)
		table.insert(LARGE, size)
	end
end
local function rt_dealloc(p: number, size: number, align: number)
	if ARENAS > 0 then
		local ch = ARENA_PAGE[p // 65536]
		if ch then
			if not HEAPS[HEAP_CUR].chunks[ch] then return end
		elseif HEAP_CUR ~= 0 then
			local cur = HEAP_CUR
			rt_heap_set(0)
			dealloc_in(p, size, align)
			rt_heap_set(cur)
			return
		end
	end
	dealloc_in(p, size, align)
end
-- __cobalt_heap_new(): a new, empty heap
local function rt_heap_new(): number
	if not HEAPS[0] then
		HEAPS[0] = { chunks = {}, list = {}, spare = {} }
		heap_save()
	end
	HEAP_NEXT += 1
	HEAPS[HEAP_NEXT] = { top = 0, limit = 0, free = table.create(71, 0), large = {}, chunks = {}, list = {} }
	ARENAS += 1
	return HEAP_NEXT
end
-- __cobalt_heap_clone(h): a heap that holds what h does, at the same addresses (each keeps its
-- own copy of their contents, which is the caller's to arrange)
local function rt_heap_clone(id: number): number
	if id == HEAP_CUR then heap_save() end
	local h = HEAPS[id]
	local c = rt_heap_new()
	local n = HEAPS[c]
	n.top, n.limit, n.free, n.large = h.top, h.limit, table.clone(h.free), table.clone(h.large)
	for _, ch in h.list do
		ch.refs += 1
		n.chunks[ch] = true
		table.insert(n.list, ch)
	end
	return c
end
-- __cobalt_heap_drop(h): a heap no longer used (not the one in use); chunks no other heap
-- holds are kept for new chunks
local function rt_heap_drop(id: number)
	local h = HEAPS[id]
	if not h or id == 0 or id == HEAP_CUR then return end
	HEAPS[id] = nil
	ARENAS -= 1
	for _, ch in h.list do
		ch.refs -= 1
		if ch.refs == 0 then
			for pg = ch.base // 65536, (ch.base + ch.size) // 65536 - 1 do
				ARENA_PAGE[pg] = nil
			end
			table.insert(HEAPS[0].spare, ch.base)
			table.insert(HEAPS[0].spare, ch.size)
		end
	end
end
-- __cobalt_heap_chunks(h, out, max): the ranges holding h's blocks, as (start, bytes in use)
-- pairs at out; returns how many there are
local function rt_heap_chunks(id: number, out: number, max: number): number
	if id == HEAP_CUR then heap_save() end
	local h = HEAPS[id]
	if not h then return 0 end
	for i, ch in h.list do
		if i <= max then
			local used = ch.size
			if h.top >= ch.base and h.top <= ch.base + ch.size then used = h.top - ch.base end
			buffer.writeu32(MEM, out + (i - 1) * 8, ch.base)
			buffer.writeu32(MEM, out + (i - 1) * 8 + 4, used)
		end
	end
	return #h.list
end
local function rt_alloc_zeroed(size: number, align: number): number
	local p = rt_alloc(size, align)
	buffer.fill(MEM, p, 0, size)
	return p
end
-- std::alloc::System's heap. MIR inlining can fold System's GlobalAlloc, and dlmalloc's own
-- methods, into std, so System is reached through entry points that free or reallocate without
-- a size (dlmalloc's inner `free(mem)`, `realloc(mem, n)`). Each System allocation therefore
-- carries an 8-byte header just below it: a word for the block's class or size, and below it
-- the offset back to the block (the alignment, >= 8). The word is the class (< 128) when the
-- offset is 8, which malloc and free handle inline (and the offset is not written); 128 + the
-- class for a block of a class at another offset; and the size (> 4 MiB) for a large block.
-- Memory is always freed by the allocator that allocated it, so these never meet `rt_alloc`'s
-- plain blocks.
local function rt_sys_alloc(size: number, align: number, zeroed: boolean): number
	local a = if align > 8 then align else 8
	local b, c, s = heap_alloc(size + a, a)
	local p = b + a
	buffer.writeu32(MEM, p - 8, a)
	buffer.writeu32(MEM, p - 4, if c == 0 then s elseif a == 8 then c else 128 + c)
	if zeroed then
		buffer.fill(MEM, p, 0, size)
	end
	return p
end
-- a System allocation's block: its offset below p (the alignment) and its size
local function sys_block(p: number): (number, number)
	local w = buffer.readu32(MEM, p - 4)
	if w < 128 then return 8, HEAP_CLS[512 + w] end
	if w < 256 then return buffer.readu32(MEM, p - 8), HEAP_CLS[384 + w] end
	return buffer.readu32(MEM, p - 8), w
end
-- malloc_usable_size
local function rt_usable(p: number): number
	local a, s = sys_block(p)
	return s - a
end
local function rt_sys_free(p: number)
	if p ~= 0 then
		local a, s = sys_block(p)
		rt_dealloc(p - a, s, a)
	end
end
local function rt_sys_realloc(p: number, newsize: number): number
	local a, s = sys_block(p)
	-- it still fits, and keeps at least half of the block
	local t = newsize + a
	if t <= s and t * 2 >= s then return p end
	local q = rt_sys_alloc(newsize, a, false)
	buffer.copy(MEM, q, MEM, p, math.min(s - a, newsize))
	rt_sys_free(p)
	return q
end
-- <System as Allocator>: size 0 is a dangling, aligned pointer (std's `layout.dangling_ptr()`)
-- and is never freed
local function rt_sys_alloc_impl(size: number, align: number, zeroed: boolean): number
	if size == 0 then
		return align
	end
	return rt_sys_alloc(size, align, zeroed)
end
local function rt_sys_dealloc_nz(p: number, size: number)
	if size ~= 0 then
		rt_sys_free(p)
	end
end
local function rt_realloc(p: number, size: number, align: number, newsize: number): number
	local c0 = heap_class(size, align)
	if c0 ~= 0 and c0 == heap_class(newsize, align) then return p end
	local q = rt_alloc(newsize, align)
	buffer.copy(MEM, q, MEM, p, math.min(size, newsize))
	rt_dealloc(p, size, align)
	return q
end

-- stdio: line buffered; stdout -> print, stderr -> warn (recent stderr kept for abort).
-- A host can take the bytes unbuffered instead by setting _G.COBALT_WRITE(fd, s).
local LINEBUF: { string } = { "", "" }
local RECENT_ERR: { string } = {}
local warn_ = (warn :: any) or function(...) print(...) end
local function rt_write(fd: number, p: number, n: number)
	local hw = (_G :: any).COBALT_WRITE
	if hw then
		hw(fd, buffer.readstring(MEM, p, n))
		return
	end
	local s = LINEBUF[fd] .. buffer.readstring(MEM, p, n)
	while true do
		local i = string.find(s, "\n", 1, true)
		if not i then break end
		local line = string.sub(s, 1, i - 1)
		s = string.sub(s, i + 1)
		if fd == 1 then
			print(line)
		else
			warn_(line)
			table.insert(RECENT_ERR, line)
			if #RECENT_ERR > 16 then table.remove(RECENT_ERR, 1) end
		end
	end
	LINEBUF[fd] = s
end
local function rt_write_owned(fd: number, p: number, n: number, cap: number)
	rt_write(fd, p, n)
	if cap > 0 then rt_dealloc(p, cap, 1) end
end
local function rt_abort()
	if LINEBUF[2] ~= "" then
		table.insert(RECENT_ERR, LINEBUF[2])
		LINEBUF[2] = ""
	end
	local msg = table.concat(RECENT_ERR, "\n")
	table.clear(RECENT_ERR)
	error(if msg == "" then "aborted" else msg, 0)
end

-- std panic hook: message (ptr,len; ptr 0 = non-string payload) and &Location field offsets
local function rt_panic_msg(mp: number, ml: number, loc: number, fo: number, lo: number, co: number)
	local msg = if mp ~= 0 then buffer.readstring(MEM, mp, ml) else "Box<dyn Any>"
	local where_ = ""
	if loc ~= 0 then
		local fp = buffer.readu32(MEM, loc + fo)
		local fl = buffer.readu32(MEM, loc + fo + 4)
		where_ = string.format(" at %s:%d:%d", buffer.readstring(MEM, fp, fl), buffer.readu32(MEM, loc + lo), buffer.readu32(MEM, loc + co))
	end
	table.insert(RECENT_ERR, "panicked" .. where_ .. ":\n" .. msg)
end
-- Luau values referenced from Rust: handle ids (0 = nil)
local rt_H: { any } = {}
local rt_Hfree: { number } = {}
local rt_Hn = 0
local function rt_href(v: any): number
	if v == nil then return 0 end
	local n = #rt_Hfree
	local id
	if n > 0 then
		id = rt_Hfree[n]
		rt_Hfree[n] = nil
	else
		rt_Hn += 1
		id = rt_Hn
	end
	rt_H[id] = v
	return id
end
local function rt_hget(id: number): any
	return rt_H[id]
end
local function rt_hdrop(id: number)
	if id ~= 0 and rt_H[id] ~= nil then
		rt_H[id] = nil
		table.insert(rt_Hfree, id)
	end
end
-- EnumItem of an enum by value (cached per enum)
local rt_enum_cache: { [any]: { [number]: any } } = {}
local function rt_enum(e: any, v: number): any
	local m = rt_enum_cache[e]
	if not m then
		m = {}
		for _, it in e:GetEnumItems() do
			m[it.Value] = it
		end
		rt_enum_cache[e] = m
	end
	return m[v]
end
local function rt_str(p: number, n: number): string
	return buffer.readstring(MEM, p, n)
end
-- a Luau string as a Rust-heap allocation (ptr, len) for String::from_raw_parts
local function rt_str_out(s: string): (number, number)
	local n = #s
	if n == 0 then return 1, 0 end
	local p = rt_alloc(n, 1)
	buffer.writestring(MEM, p, s)
	return p, n
end
-- call a function that may yield (task.wait, :Wait(), ...) from Rust. While this coroutine is
-- suspended, Rust code entered from elsewhere runs on a pooled shadow-stack segment that holds
-- no suspended frames, so it cannot overwrite them.
local rt_segs: { number } = {}
local rt_susp: { [any]: number } = {}
local function rt_seg_busy(s: number, own: number): boolean
	if own > s and own <= s + 65536 then return true end
	for _, q in rt_susp do
		if q > s and q <= s + 65536 then return true end
	end
	return false
end
local function rt_yield(f: (...any) -> ...any, ...: any): ...any
	local sp = SP
	local seg = nil
	for _, s in rt_segs do
		if not rt_seg_busy(s, sp) then
			seg = s
			break
		end
	end
	if not seg then
		seg = rt_alloc(65536, 16)
		table.insert(rt_segs, seg)
	end
	local key = {}
	rt_susp[key] = sp
	local lim = SP_LIMIT
	SP = seg + 65536
	SP_LIMIT = seg
	local r = table.pack(f(...))
	rt_susp[key] = nil
	SP = sp
	SP_LIMIT = lim
	return table.unpack(r, 1, r.n)
end
-- preemption (passes::preempt): a loop of a program's calls this now and then; every few
-- milliseconds, the hook (rt_set_preempt: the kernel's yield) runs, on a thread of the program
-- (not on a host task running a group's code, say)
local PREEMPT: (() -> ())? = nil
local PREEMPT_T = 0
local function rt_set_preempt(f: () -> ())
	PREEMPT = f
end
local function rt_preempt()
	local now = os.clock()
	if now - PREEMPT_T >= 0.008 then
		PREEMPT_T = now
		local f = PREEMPT
		if f and CO_THREADS[coroutine.running()] then
			f()
		end
	end
end
local function rt_print(p: number, n: number)
	print(buffer.readstring(MEM, p, n))
end
local function rt_trap(p: number, n: number)
	error(buffer.readstring(MEM, p, n), 0)
end
-- a function's frame would reach below the end of the current shadow stack
local function rt_stack_overflow()
	error("stack overflow", 0)
end
-- Stack unwinding (fork; see Cobalt's passes/unwind.rs). While unwinding (UWS 1), each
-- function on the way up saves its site and live variables (innermost first); a rewind
-- (UWS 2) restores them from the outermost frame down. A finished unwind is a state: its
-- frames, and the stack pointer and limit at the unwind.
local UW_FR: { any } = {}
local UW_REW: { any } = {}
local UW_POS = 0
local UW_VAL = 0
local UW_TAG = 0
local UW_SP, UW_LIM = 0, 0
local UW_STATES: { [number]: { any } } = {}
local UW_NEXT = 0
local function rt_uw_unwind(tag: number): number
	if UWS == 2 then
		UWS = 0
		UW_REW = {}
		return UW_VAL
	end
	UWS = 1
	UW_FR = {}
	UW_TAG = tag
	UW_SP, UW_LIM = SP, SP_LIMIT
	return 0
end
local function rt_uw_save(k: number, ...: any)
	UW_FR[#UW_FR + 1] = table.pack(k, ...)
end
-- (a frame with many values: saved and loaded in parts)
local function rt_uw_add(...: any)
	local fr = UW_FR[#UW_FR]
	for i = 1, select("#", ...) do
		fr[fr.n + i] = (select(i, ...))
	end
	fr.n += select("#", ...)
end
local function rt_uw_part(at: number, n: number): ...any
	return table.unpack(UW_REW[UW_POS], 2 + at, 1 + at + n)
end
local function rt_uw_pop()
	UW_POS -= 1
end
local function rt_uw_site(): number
	return UW_REW[UW_POS][1]
end
local function rt_uw_load(): ...any
	local fr = UW_REW[UW_POS]
	UW_POS -= 1
	return table.unpack(fr, 2, fr.n)
end
-- __cobalt_unwind_call(FN[f], arg, u), u = { state, tag, value } (i32s): f(arg), or a rewind
-- of u.state (its stack pointer too) when it is set. An unwind that reaches it leaves the
-- stack pointer where the unwind was, below the frames' memory.
local function rt_uw_call(f: (number) -> number, arg: number, u: number): number
	local sp, lim = SP, SP_LIMIT
	local h = buffer.readi32(MEM, u)
	if h ~= 0 then
		local st = UW_STATES[h]
		UWS = 2
		UW_REW = st[1]
		UW_POS = #st[1]
		UW_VAL = buffer.readi32(MEM, u + 8)
		-- on the stack of the unwind, new frames go below both the frames and the caller's;
		-- elsewhere (another thread), the frames' stack becomes this one's
		if SP_LIMIT == st[3] then
			SP = math.min(SP, st[2])
		else
			SP, SP_LIMIT = st[2], st[3]
		end
	end
	local ok, r = pcall(f, arg)
	if not ok then
		UWS = 0
		SP, SP_LIMIT = sp, lim
		error(r, 0)
	end
	if UWS == 1 then
		UWS = 0
		UW_NEXT += 1
		UW_STATES[UW_NEXT] = { UW_FR, UW_SP, UW_LIM }
		UW_FR = {}
		buffer.writei32(MEM, u, UW_NEXT)
		buffer.writei32(MEM, u + 4, UW_TAG)
		return 0
	end
	buffer.writei32(MEM, u, 0)
	SP, SP_LIMIT = sp, lim
	return r
end
local function rt_uw_free(h: number)
	UW_STATES[h] = nil
end
local function rt_mem_size(): number
	return buffer.len(MEM)
end
local function rt_mem_grow(n: number): number
	local old = buffer.len(MEM)
	heap_grow(old + n)
	return old
end
local function rt_random(p: number, n: number)
	for i = 0, n - 1 do
		buffer.writeu8(MEM, p + i, math.random(0, 255))
	end
end
local function rt_clock(): number
	return os.clock()
end
local function rt_heap_base(): number
	return HEAP_BASE
end
-- time as (secs lo, secs hi, nanos)
local function rt_instant(): (number, number, number)
	local t = os.clock()
	local secs = math.floor(t)
	return secs, 0, math.floor((t - secs) * 1e9)
end
local function rt_systime(): (number, number, number)
	local dt = (DateTime :: any)
	local ms = if dt then dt.now().UnixTimestampMillis else os.time() * 1000
	local secs = ms // 1000
	return secs % 0x100000000, secs // 0x100000000, (ms % 1000) * 1000000
end

-- 128-bit integers as four u32 limbs (least significant first)
local function add128(a0: number, a1: number, a2: number, a3: number, b0: number, b1: number, b2: number, b3: number): (number, number, number, number)
	local r0 = a0 + b0
	local c = if r0 >= 0x100000000 then 1 else 0
	r0 -= c * 0x100000000
	local r1 = a1 + b1 + c
	c = if r1 >= 0x100000000 then 1 else 0
	r1 -= c * 0x100000000
	local r2 = a2 + b2 + c
	c = if r2 >= 0x100000000 then 1 else 0
	r2 -= c * 0x100000000
	return r0, r1, r2, (a3 + b3 + c) % 0x100000000
end
local function sub128(a0: number, a1: number, a2: number, a3: number, b0: number, b1: number, b2: number, b3: number): (number, number, number, number)
	local r0 = a0 - b0
	local c = if r0 < 0 then 1 else 0
	r0 += c * 0x100000000
	local r1 = a1 - b1 - c
	c = if r1 < 0 then 1 else 0
	r1 += c * 0x100000000
	local r2 = a2 - b2 - c
	c = if r2 < 0 then 1 else 0
	r2 += c * 0x100000000
	return r0, r1, r2, (a3 - b3 - c) % 0x100000000
end
local function neg128(a0: number, a1: number, a2: number, a3: number): (number, number, number, number)
	return sub128(0, 0, 0, 0, a0, a1, a2, a3)
end
-- full product limbs (n result limbs)
local function mulwide(a: { number }, b: { number }, n: number): { number }
	local r = table.create(n, 0)
	for i = 1, 4 do
		if a[i] ~= 0 then
			for j = 1, 4 do
				local k = i + j - 1
				if k > n then break end
				local lo, hi = mulu32(a[i], b[j])
				local add = lo
				local kk = k
				while add ~= 0 and kk <= n do
					local t = r[kk] + add
					r[kk] = t % 0x100000000
					add = (t - r[kk]) / 0x100000000
					kk += 1
				end
				add = hi
				kk = k + 1
				while add ~= 0 and kk <= n do
					local t = r[kk] + add
					r[kk] = t % 0x100000000
					add = (t - r[kk]) / 0x100000000
					kk += 1
				end
			end
		end
	end
	return r
end
local function mul128(a0: number, a1: number, a2: number, a3: number, b0: number, b1: number, b2: number, b3: number): (number, number, number, number)
	if a1 == 0 and a2 == 0 and a3 == 0 and b1 == 0 and b2 == 0 and b3 == 0 then
		local lo, hi = mulu32(a0, b0)
		return lo, hi, 0, 0
	end
	local r = mulwide({ a0, a1, a2, a3 }, { b0, b1, b2, b3 }, 4)
	return r[1], r[2], r[3], r[4]
end
local function cmpu128(a0: number, a1: number, a2: number, a3: number, b0: number, b1: number, b2: number, b3: number): number
	if a3 ~= b3 then return if a3 < b3 then -1 else 1 end
	if a2 ~= b2 then return if a2 < b2 then -1 else 1 end
	if a1 ~= b1 then return if a1 < b1 then -1 else 1 end
	if a0 ~= b0 then return if a0 < b0 then -1 else 1 end
	return 0
end
local function cmp128(a0: number, a1: number, a2: number, a3: number, b0: number, b1: number, b2: number, b3: number, signed: boolean): number
	if signed then
		local na, nb = a3 >= 0x80000000, b3 >= 0x80000000
		if na ~= nb then return if na then -1 else 1 end
	end
	return cmpu128(a0, a1, a2, a3, b0, b1, b2, b3)
end
local function shl128(a0: number, a1: number, a2: number, a3: number, n: number): (number, number, number, number)
	local a = { a0, a1, a2, a3 }
	local w = n // 32
	local s = n % 32
	local r = { 0, 0, 0, 0 }
	for i = 4, 1, -1 do
		local src = i - w
		if src >= 1 then
			local v = bit32.lshift(a[src], s)
			if s > 0 and src - 1 >= 1 then v = bit32.bor(v, bit32.rshift(a[src - 1], 32 - s)) end
			r[i] = v
		end
	end
	return r[1], r[2], r[3], r[4]
end
local function shr128x(a0: number, a1: number, a2: number, a3: number, n: number, fill: number): (number, number, number, number)
	local a = { a0, a1, a2, a3 }
	local w = n // 32
	local s = n % 32
	local r = { fill, fill, fill, fill }
	for i = 1, 4 do
		local src = i + w
		if src <= 4 then
			local hiword = if src + 1 <= 4 then a[src + 1] else fill
			local v = bit32.rshift(a[src], s)
			if s > 0 then v = bit32.bor(v, bit32.lshift(hiword, 32 - s)) end
			r[i] = v
		end
	end
	return r[1], r[2], r[3], r[4]
end
local function shr128(a0: number, a1: number, a2: number, a3: number, n: number): (number, number, number, number)
	return shr128x(a0, a1, a2, a3, n, 0)
end
local function sar128(a0: number, a1: number, a2: number, a3: number, n: number): (number, number, number, number)
	return shr128x(a0, a1, a2, a3, n, if a3 >= 0x80000000 then 0xFFFFFFFF else 0)
end
local function udivmod128(a0: number, a1: number, a2: number, a3: number, b0: number, b1: number, b2: number, b3: number): (number, number, number, number, number, number, number, number)
	if a2 == 0 and a3 == 0 and b2 == 0 and b3 == 0 then
		local ql, qh, rl, rh = udivmod64(a0, a1, b0, b1)
		return ql, qh, 0, 0, rl, rh, 0, 0
	end
	local q = { 0, 0, 0, 0 }
	local r0, r1, r2, r3 = 0, 0, 0, 0
	local a = { a0, a1, a2, a3 }
	for i = 127, 0, -1 do
		r0, r1, r2, r3 = shl128(r0, r1, r2, r3, 1)
		r0 = bit32.bor(r0, bit32.extract(a[i // 32 + 1], i % 32))
		if cmpu128(r0, r1, r2, r3, b0, b1, b2, b3) >= 0 then
			r0, r1, r2, r3 = sub128(r0, r1, r2, r3, b0, b1, b2, b3)
			q[i // 32 + 1] = bit32.replace(q[i // 32 + 1], 1, i % 32)
		end
	end
	return q[1], q[2], q[3], q[4], r0, r1, r2, r3
end
local function udiv128(a0: number, a1: number, a2: number, a3: number, b0: number, b1: number, b2: number, b3: number): (number, number, number, number)
	local q0, q1, q2, q3 = udivmod128(a0, a1, a2, a3, b0, b1, b2, b3)
	return q0, q1, q2, q3
end
local function urem128(a0: number, a1: number, a2: number, a3: number, b0: number, b1: number, b2: number, b3: number): (number, number, number, number)
	local _, _, _, _, r0, r1, r2, r3 = udivmod128(a0, a1, a2, a3, b0, b1, b2, b3)
	return r0, r1, r2, r3
end
local function idiv128(a0: number, a1: number, a2: number, a3: number, b0: number, b1: number, b2: number, b3: number): (number, number, number, number)
	local na, nb = a3 >= 0x80000000, b3 >= 0x80000000
	if na then a0, a1, a2, a3 = neg128(a0, a1, a2, a3) end
	if nb then b0, b1, b2, b3 = neg128(b0, b1, b2, b3) end
	local q0, q1, q2, q3 = udivmod128(a0, a1, a2, a3, b0, b1, b2, b3)
	if na ~= nb then return neg128(q0, q1, q2, q3) end
	return q0, q1, q2, q3
end
local function irem128(a0: number, a1: number, a2: number, a3: number, b0: number, b1: number, b2: number, b3: number): (number, number, number, number)
	local na = a3 >= 0x80000000
	if na then a0, a1, a2, a3 = neg128(a0, a1, a2, a3) end
	if b3 >= 0x80000000 then b0, b1, b2, b3 = neg128(b0, b1, b2, b3) end
	local _, _, _, _, r0, r1, r2, r3 = udivmod128(a0, a1, a2, a3, b0, b1, b2, b3)
	if na then return neg128(r0, r1, r2, r3) end
	return r0, r1, r2, r3
end
local function addo128(a0: number, a1: number, a2: number, a3: number, b0: number, b1: number, b2: number, b3: number, signed: boolean): (number, number, number, number, number)
	local r0, r1, r2, r3 = add128(a0, a1, a2, a3, b0, b1, b2, b3)
	local o
	if signed then
		local sa, sb, sr = a3 >= 0x80000000, b3 >= 0x80000000, r3 >= 0x80000000
		o = sa == sb and sr ~= sa
	else
		o = cmpu128(r0, r1, r2, r3, a0, a1, a2, a3) < 0
	end
	return r0, r1, r2, r3, if o then 1 else 0
end
local function subo128(a0: number, a1: number, a2: number, a3: number, b0: number, b1: number, b2: number, b3: number, signed: boolean): (number, number, number, number, number)
	local r0, r1, r2, r3 = sub128(a0, a1, a2, a3, b0, b1, b2, b3)
	local o
	if signed then
		local sa, sb, sr = a3 >= 0x80000000, b3 >= 0x80000000, r3 >= 0x80000000
		o = sa ~= sb and sr ~= sa
	else
		o = cmpu128(a0, a1, a2, a3, b0, b1, b2, b3) < 0
	end
	return r0, r1, r2, r3, if o then 1 else 0
end
local function mulo128(a0: number, a1: number, a2: number, a3: number, b0: number, b1: number, b2: number, b3: number, signed: boolean): (number, number, number, number, number)
	local na, nb = false, false
	if signed then
		na, nb = a3 >= 0x80000000, b3 >= 0x80000000
		if na then a0, a1, a2, a3 = neg128(a0, a1, a2, a3) end
		if nb then b0, b1, b2, b3 = neg128(b0, b1, b2, b3) end
	end
	local r = mulwide({ a0, a1, a2, a3 }, { b0, b1, b2, b3 }, 8)
	local o = r[5] ~= 0 or r[6] ~= 0 or r[7] ~= 0 or r[8] ~= 0
	local r0, r1, r2, r3 = r[1], r[2], r[3], r[4]
	if signed then
		if na ~= nb then
			o = o or r3 > 0x80000000 or (r3 == 0x80000000 and (r0 ~= 0 or r1 ~= 0 or r2 ~= 0))
			r0, r1, r2, r3 = neg128(r0, r1, r2, r3)
		else
			o = o or r3 >= 0x80000000
		end
	end
	return r0, r1, r2, r3, if o then 1 else 0
end
local function i128tof(a0: number, a1: number, a2: number, a3: number, signed: boolean): number
	local neg = signed and a3 >= 0x80000000
	if neg then a0, a1, a2, a3 = neg128(a0, a1, a2, a3) end
	local v = ((a3 * 0x100000000 + a2) * 0x100000000 + a1) * 0x100000000 + a0
	return if neg then -v else v
end
local function ftoi128(x: number, signed: boolean): (number, number, number, number)
	if x ~= x then return 0, 0, 0, 0 end
	x = trunc(x)
	local neg = x < 0
	if neg and not signed then return 0, 0, 0, 0 end
	local m = math.abs(x)
	local limit = if signed then 2 ^ 127 else 2 ^ 128
	if m >= limit then
		if not signed then return 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF end
		if neg then return 0, 0, 0, 0x80000000 end
		return 0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF, 0x7FFFFFFF
	end
	local r = {}
	for i = 1, 4 do
		local q = math.floor(m / 0x100000000)
		r[i] = m - q * 0x100000000
		m = q
	end
	if neg then return neg128(r[1], r[2], r[3], r[4]) end
	return r[1], r[2], r[3], r[4]
end

-- static data decoder (base64, no padding)
local function b64write(at: number, s: string)
	local dec = table.create(256, 0)
	local abc = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
	for i = 1, 64 do dec[string.byte(abc, i)] = i - 1 end
	local n = #s
	local i = 1
	while i + 3 <= n do
		local a, b, c, d = string.byte(s, i, i + 3)
		local v = dec[a] * 262144 + dec[b] * 4096 + dec[c] * 64 + dec[d]
		buffer.writeu8(MEM, at, v // 65536)
		buffer.writeu8(MEM, at + 1, (v // 256) % 256)
		buffer.writeu8(MEM, at + 2, v % 256)
		at += 3
		i += 4
	end
	local rem = n - i + 1
	if rem >= 2 then
		local a, b = string.byte(s, i, i + 1)
		local v = dec[a] * 262144 + dec[b] * 4096
		if rem == 3 then v += dec[string.byte(s, i + 2)] * 64 end
		buffer.writeu8(MEM, at, v // 65536)
		if rem == 3 then buffer.writeu8(MEM, at + 1, (v // 256) % 256) end
	end
end

-- C runtime (Cobalt)
local function f32_bits(x: number): number
	buffer.writef32(SCR, 0, x)
	return buffer.readu32(SCR, 0)
end
local function bits_f32(u: number): number
	buffer.writeu32(SCR, 0, u)
	return buffer.readf32(SCR, 0)
end
local function f64_bits(x: number): (number, number)
	buffer.writef64(SCR, 0, x)
	return buffer.readu32(SCR, 0), buffer.readu32(SCR, 4)
end
local function bits_f64(lo: number, hi: number): number
	buffer.writeu32(SCR, 0, lo)
	buffer.writeu32(SCR, 4, hi)
	return buffer.readf64(SCR, 0)
end
local function roundeven(x: number): number
	local f = math.floor(x)
	local d = x - f
	if d > 0.5 or (d == 0.5 and f % 2 == 1) then return f + 1 end
	return f
end
-- malloc and free: rt_sys_alloc and rt_sys_free, with the common case (a block of a size class
-- whose free list has one, no heaps but heap 0) small enough for Luau to inline
local function rt_malloc(n: number): number
	local i = (n + 15) // 8
	if i <= 512 then
		local c = HEAP_CLS[i]
		local b = FREE[c]
		if b ~= 0 then
			FREE[c] = buffer.readu32(MEM, b)
			buffer.writeu32(MEM, b + 4, c)
			return b + 8
		end
	end
	return rt_sys_alloc(n, 8, false)
end
local function rt_calloc(n: number, s: number): number
	local p = rt_malloc(n * s)
	buffer.fill(MEM, p, 0, n * s)
	return p
end
local function rt_free(p: number)
	if p ~= 0 then
		local c = buffer.readu32(MEM, p - 4)
		if c < 128 and ARENAS == 0 then
			buffer.writeu32(MEM, p - 8, FREE[c])
			FREE[c] = p - 8
		else
			rt_sys_free(p)
		end
	end
end
local function rt_realloc_c(p: number, n: number): number
	if p == 0 then return rt_sys_alloc(n, 8, false) end
	return rt_sys_realloc(p, n)
end
local function rt_aligned_alloc(a: number, n: number): number
	return rt_sys_alloc(n, a, false)
end
-- (Cobalt's POSIX kernel allocates from heap 0, whichever heap the program uses)
local function rt_kalloc(a: number, n: number): number
	if HEAP_CUR == 0 then return rt_sys_alloc(n, a, false) end
	local cur = HEAP_CUR
	rt_heap_set(0)
	local p = rt_sys_alloc(n, a, false)
	rt_heap_set(cur)
	return p
end
local function rt_kfree(p: number)
	if HEAP_CUR == 0 then return rt_sys_free(p) end
	local cur = HEAP_CUR
	rt_heap_set(0)
	rt_sys_free(p)
	rt_heap_set(cur)
end
local function rt_flush()
	for fd = 1, 2 do
		if LINEBUF[fd] ~= "" then
			rt_write(fd, 0, 0)
			local s = LINEBUF[fd]
			LINEBUF[fd] = ""
			if fd == 1 then print(s) else warn_(s) end
		end
	end
end
local function rt_putchar(c: number): number
	LINEBUF[1] ..= string.char(c % 256)
	if c % 256 == 10 then
		rt_write(1, 0, 0)
	end
	return c
end
local function rt_puts(p: number): number
	rt_write(1, p, rt_strlen(p))
	rt_putchar(10)
	return 0
end
local function rt_exit(code: number)
	rt_flush()
	error({ cobalt_exit = code }, 0)
end
-- setjmp/longjmp and exceptions: errors carried as tables
local SJ_NEXT = 0
local function rt_sjtok(): number
	SJ_NEXT = SJ_NEXT % 4294967295 + 1
	return SJ_NEXT
end
local ERR_MT = { __tostring = function(e) if e.cxx then return "uncaught C++ exception" end return "longjmp to a setjmp that is no longer active" end }
local function rt_longjmp(tok: number, v: number)
	error(setmetatable({ sj = tok, v = if v == 0 then 1 else v }, ERR_MT), 0)
end
local function rt_throw(o: number)
	error(setmetatable({ cxx = o, ty = 0 }, ERR_MT), 0)
end
-- classify an error caught by a protected call: (1, token, value) for longjmp,
-- (2, exception, type) for C++ exceptions; anything else propagates
-- an error caught where a longjmp or a C++ exception may land (xpcall's handler): a runtime
-- error keeps where it happened, since rt_catch raises it again from elsewhere
local function rt_trace(e: any): any
	if type(e) == "string" and not string.find(e, "stack traceback:", 1, true) then
		return debug.traceback(e, 2)
	end
	return e
end
local function rt_catch(e: any): (number, number, number)
	if type(e) == "table" then
		if e.sj then return 1, e.sj, e.v end
		if e.cxx then return 2, e.cxx, e.ty end
	end
	error(e, 0)
end
local function rt_rethrow(status: number, a: number, b: number)
	if status == 1 then error(setmetatable({ sj = a, v = b }, ERR_MT), 0) end
	error(setmetatable({ cxx = a, ty = b }, ERR_MT), 0)
end
-- a Luau string as a NUL-terminated C string on the C heap (freed with free())
local function rt_cstr(s: string): number
	local n = #s
	local p = rt_malloc(n + 1)
	buffer.writestring(MEM, p, s)
	buffer.writeu8(MEM, p + n, 0)
	return p
end
-- write numbers into a C array of doubles
local function rt_outf(p: number, ...: number)
	for i = 1, select("#", ...) do
		buffer.writef64(MEM, p + (i - 1) * 8, (select(i, ...)))
	end
end
