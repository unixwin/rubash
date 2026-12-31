x=a
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x" in
      a*)
        if [[ $x = a* ]]; then
          i=0
          until (( i >= 2 )); do
            (( ++i ))
            :
            set -o pipefail
            {
              x+=z
              printf '%s ' "77:$x:$v"
              echo "err:$x" >&2
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            if (( i == 2 )); then break; fi
          done
        else
          echo "no:$x"
        fi
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
