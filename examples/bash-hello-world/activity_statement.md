# Bash division

Write and submit a Bash script named `divide.sh`. It receives two positional parameters, `a` and `b`, and prints the result of `a / b`. A valid number has an optional minus sign, one or more digits, and optionally a decimal point followed by one or more digits. A zero divisor includes forms such as `-0` and `0.00`.

- For numeric parameters with nonzero `b`, print the quotient and exit with status 0.
- For two valid numbers with zero `b`, print `Division by 0` to standard error and exit with status 99.
- If the argument count differs from two or either parameter is invalid, print `Incorrect parameter format` to standard error and exit with status 1.

| Arguments | Status and points | Output and points |
| --- | --- | --- |
| `12 3` | `0` (1) | `4` or `4` with a decimal point and one or more zeros on stdout (5) |
| `12 0` | `99` (1) | `Division by 0` on stderr (1) |
| `twelve 3` | `1` (1) | `Incorrect parameter format` on stderr (1) |

Use the specified output exactly, with an optional single trailing newline. The three invocations run independently and sample the required behavior. They cannot establish correctness for all numeric inputs.
