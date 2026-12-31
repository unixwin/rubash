x=ax
trap 'echo "ERR:$?:$x"' ERR
[[ $x = a* ]] && {
  (
    (
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          printf '%s\0' "22:$?:$x"
          (( n % 2 ))
          return "$?"
        }
        ! inner "$@"
        echo "fn:$?:$x"
      }
      outer "$x" b
      exit 0
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
} || echo "fallback:$?"
trap - ERR
echo "end:$?:$x"
