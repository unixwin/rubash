shopt -u extglob
a=(blue +(green) red)
printf '%s\n' "${a[@]}"
