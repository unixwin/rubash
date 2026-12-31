x=ax
i=0
while (( i < 2 )); do
  (( ++i ))
  if [[ $x = b* ]]; then continue; fi
  (
    (
      trap 'echo "ERR:$?:$x"' ERR
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          printf '<%s>\n' "71:$x:$v" >&2
          (exit 7)
          return 0
        }
        inner "$@" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
      trap - ERR
      exit "$?"
    ) &
    wait "$!"
    echo "wait:$?"
  )
  :
done
