x=ab
{
  if [[ $x = a* ]]; then
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (
          set -m
          (
            (( n+=1 ))
            printf '%s\n' "5:$?:$x"
            :
            exit 0
          ) &
          wait -f %+
          echo "wait:$?"
        )
        return 0
      }
      ! inner a "$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  else
    echo "no:$x"
  fi
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
