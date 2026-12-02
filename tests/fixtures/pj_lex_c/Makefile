# Makefile —— 词法模式（%mode lex）产物，由 HareParse 自动生成
#
# 目标：
#   make        默认编译静态库 liblexer.a 与演示程序 lexer_demo
#   make lib    只编译静态库 liblexer.a
#   make demo   只编译演示程序 lexer_demo
#   make run    编译并运行演示程序（从标准输入读到 EOF，逐个打印 Token 类型）
#   make clean  删除中间文件与产物
#
# 产物里**没有解析器**：liblexer.a 只有词法器与 Token 名 / 词素接口。

CC      = gcc
AR      = ar
CFLAGS  = -std=c99 -Wall -Wextra -O2
LDLIBS  = -lm
ARFLAGS = rcs

LIB_SRCS  := lexer.c parser_token.c
DEMO_SRCS := main.c
HDRS      := lexer.h parser_token.h

LIB_OBJS  := $(LIB_SRCS:.c=.o)
DEMO_OBJS := $(DEMO_SRCS:.c=.o)

LIB    := liblexer.a
TARGET := lexer_demo

.PHONY: all lib demo run clean

all: $(LIB) $(TARGET)

lib: $(LIB)

demo: $(TARGET)

$(LIB): $(LIB_OBJS)
	$(AR) $(ARFLAGS) $@ $^

$(TARGET): $(DEMO_OBJS) $(LIB)
	$(CC) $(CFLAGS) -o $@ $(DEMO_OBJS) $(LIB) $(LDLIBS)

%.o: %.c $(HDRS)
	$(CC) $(CFLAGS) -c $< -o $@

run: $(TARGET)
	./$(TARGET) $(ARGS)

clean:
	rm -f $(LIB_OBJS) $(DEMO_OBJS) $(LIB) $(TARGET)
