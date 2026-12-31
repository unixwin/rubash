x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x" in
      a|b?)
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          set -o pipefail
          {
            (( n+=1 ))
            printf '%s\0' "69:$x" >&2
            (( n % 2 ))
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          if [[ $x = b* ]]; then break; fi
          :
        done
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
