x=a
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
for ((i=1;i<=3;i++)); do
  if (( i == 2 )); then continue; fi
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      (
        (
          x+=z
          printf '<%s>\n' "53:$?:$x"
          [[ $x = a* ]]
          exit 0
        ) &
        wait "$!"
        echo "wait:$?"
      )
      return 0
    }
    inner a "$x"
    echo "fn:$?:$x"
  }
  outer ab "$x"
  echo "iter:$?:$i"
done
trap - DEBUG
echo "end:$?:$x"
