x=by
{
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      trap 'echo "DEBUG:$?:$x"' DEBUG
      if [[ $x = a* ]]; then
        (
          set -m
          (
            v=$(
              (( n+=1 ))
              printf '<%s>\n' "66:$x:$i:$j" >&2
              (( n % 2 ))
            )
            echo "sub:$?:$v"
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      else
        echo "no:$x"
      fi
      trap - DEBUG
      return 3
    }
    inner a "$x"
    echo "fn:$?:$x"
  }
  outer a b
} 2>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
