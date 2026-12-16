/* SPDX-License-Identifier: GPL-2.0-or-later */
#ifndef STELA_AIR_MATH_H
#define STELA_AIR_MATH_H
/* Compiler implementation only: AIR's math, integer, conversion, derivative
 * and discard functions and LLVM's math intrinsics in NIR. */
#include "air_call.h"

/* Lowers a call of `callee`, named `name`. *result is the call's value, NULL
 * for void functions. */
enum stela_air_call_status stela_air_math_call(const struct stela_air_call_context *context,
                                               LLVMValueRef call, LLVMValueRef callee,
                                               const char *name, size_t name_bytes,
                                               nir_def **result);

/* `converted`, the integer conversion of the float `x`, with each NaN of x
 * converting to 0, as an Apple GPU converts it (measured on an M4 for every
 * integer width and sign; NVIDIA gave INT_MIN or its unsigned half). The
 * test reads x's bits, which fast math cannot fold away. */
nir_def *stela_air_nan_to_zero(nir_builder *b, nir_def *x, nir_def *converted);
#endif
