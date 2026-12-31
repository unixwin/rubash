x=by
{
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      (
        set -m
        (
          (( n+=1 ))
          printf '%s\0' "22:$x"
          (exit 6)
          exit 3
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      trap - RETURN
      return 0
    }
    inner a "$x" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer "$x" b
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
