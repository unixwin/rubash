x=b
set -o pipefail
{
  case "$x" in
    a|b?)
      {
        read -r v
        outer() {
          local x=$1
          inner() {
            local v=$x
            i=0
            while (( i < 2 )); do
              (( ++i ))
              for j in a b; do
                x+=a
                (( n+=1 ))
                printf '%s ' "97:$x:$1:$#" >&2
                (( n % 2 ))
                if (( i == 2 )); then continue 2; fi
              done
            done
            return 3
          }
          ! inner b
          echo "fn:$?:$x"
        }
        outer ab "$x"
      } 2>out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
