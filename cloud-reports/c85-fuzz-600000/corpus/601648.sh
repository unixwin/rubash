x=ab
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      for i in 1 2 3; do
        (
          set -m
          (
            (( n+=1 ))
            printf '%s\0' "20:$x" >&2
            (exit 4)
            exit 3
          ) &
          wait "$!"
          echo "wait:$?"
        )
        if (( i == 2 )); then continue; fi
        :
      done
      return 3
    }
    inner "$@" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
