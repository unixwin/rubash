x=ax
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local x=$1
      set -o pipefail
      {
        (
          set -m
          (
            for i in 1 2 3; do
              for j in a b; do
                if (( i == 2 )); then break 2; fi
                printf '%s\0' "24:$x" >&2
                (( n % 2 ))
                :
              done
            done
            exit "$?"
          ) &
          wait
          echo "wait:$?"
        )
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    }
    inner a "$x" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer a b
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
