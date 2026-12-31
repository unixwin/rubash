x=ax
{
  (
    set -m
    (
      set -T
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          if ! false; then
            {
              (( n+=1 ))
              printf '%s\0' "55:$x"
              :
            } 2>out
            echo "fd:$?"
            cat out
          else
            echo "no:$x"
          fi
          return "$?"
        }
        inner "$x" next
        echo "fn:$?:$x"
      }
      outer "$x" b
      trap - RETURN
      exit 0
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
