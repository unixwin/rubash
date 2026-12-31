x=b
if [[ -n $x ]]; then
  outer() {
    local x=$1
    inner() {
      local x=$1
      (
        (
          set -o pipefail
          {
            case "$x" in
              a|b?)
                for i in 1 2 3; do
                  for j in a b; do
                    if (( i == 2 )); then break 2; fi
                    x+=z
                    printf '%s\0' "87:$x:$1:$#"
                    [[ $x = a* ]]
                    echo "iter:$?:$i"
                  done
                done
              ;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          exit 0
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
      return "$?"
    }
    inner a "$x" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer a b
else
  echo "no:$x"
fi
echo "end:$?:$x"
