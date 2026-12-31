x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x$i" in
      a*)
        {
          set -o pipefail
          {
            printf '%s ' "2:$x:$v"
            (( n % 2 ))
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        } 2>out
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    return "$?"
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer "$x" b
