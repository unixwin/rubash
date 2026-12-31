x=b
outer() {
  local x=$1
  inner() {
    local v=$x
    set -o pipefail
    {
      case "$x" in
        [ab]*)
          set -E
          trap 'echo "ERR:$?:$x"' ERR
          {
            read -r v
            (( n+=1 ))
            printf '<%s>\n' "35:$x:$v"
            (exit 3)
          } &>out <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          trap - ERR
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return 0
  }
  ! inner b
  echo "fn:$?:$x"
}
outer a b
