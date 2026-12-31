x=a
set -o pipefail
{
  outer() {
    local x=$1
    inner() {
      local v=$x
      for i in 1 2 3; do
        for j in a b; do
          echo "iter:$?:$i"
          trap 'echo "DEBUG:$?:$x"' DEBUG
          if [[ -n $x ]]; then
            case "$x" in
              a*|b*)
                x+=z
                printf '%s ' "23:$x:$v"
                :
              ;;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
          else
            echo "no:$x"
          fi
          trap - DEBUG
          if (( i > 1 )); then break 2; fi
        done
      done
      return 0
    }
    inner "$@" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer "$x" b
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
