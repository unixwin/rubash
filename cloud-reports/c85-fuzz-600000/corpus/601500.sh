x=ax
trap 'echo "EXIT:$?:$x" >&2' EXIT
{
  read -r v
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          v=$(
            [[ $x = a* ]] && {
              (( n+=1 ))
              printf '%s\n' "41:$x:$1:$#"
              (( n % 2 ))
            } || echo "fallback:$?"
          )
          echo "sub:$?:$v"
          return "$?"
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer ab "$x"
      exit "$?"
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
