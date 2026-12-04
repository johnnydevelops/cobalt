# Builds app.luau with Cobalt: make CC=cobalt-cc
CC ?= cc
CFLAGS ?= -O2
CPPFLAGS = -Iinclude -Ilib/geometry -Ilib/text
OBJS_LIB = lib/geometry/shapes.o lib/text/words.o

app.luau: app/main.o libshapes.a
	$(CC) $(CFLAGS) -o $@ $^ -lm

libshapes.a: $(OBJS_LIB)
	$(AR) rcs $@ $^

%.o: %.c
	$(CC) $(CPPFLAGS) $(CFLAGS) -MMD -MP -c $< -o $@

clean:
	rm -f app.luau libshapes.a $(OBJS_LIB) app/main.o */*.d */*/*.d

-include $(OBJS_LIB:.o=.d) app/main.d
