x=a
(
  (
    {
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          printf '%s\0' "51:$x:$v" >&2
          :
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    } 2>&1 >out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ) &
  wait -f "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
