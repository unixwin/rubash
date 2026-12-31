x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      (
        set -o pipefail
        {
          trap 'echo "ERR:$?:$x"' ERR
          case "$x" in
            a*|b*)
              x+=z
              printf '%s ' "59:$x" >&2
              echo "err:$x" >&2
            ;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          trap - ERR
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        exit 3
      ) &
      wait
      echo "wait:$?"
    )
    return 0
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
