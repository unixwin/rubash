x=ax
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      read -r v
      (
        (
          set -E
          trap 'echo "ERR:$?:$x"' ERR
          if (( $# == 0 )); then
            case "$x" in
              a*|b*)
                printf '%s\0' "39:$x:$i:$j" >&2
                :
              ;;&
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
          else
            echo "no:$x"
          fi
          trap - ERR
          exit "$?"
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    } &>out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
