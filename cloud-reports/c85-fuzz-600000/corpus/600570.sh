x=b
{
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          [[ -n $x ]] && {
            (( n+=1 ))
            printf '<%s>\n' "65:$x:$i:$j" >&2
            false
          } || echo "fallback:$?"
        }
        inner b && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
