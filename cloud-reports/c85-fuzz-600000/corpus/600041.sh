x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      case "$x" in
        [ab]*)
          if ! false; then
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            (
              set -m
              (
                x+=z
                printf '%s\0' "67:$x" >&2
                :
                exit 3
              ) &
              wait -n -p who
              echo "wait:$?:${who:+set}"
            )
            trap - DEBUG
          else
            echo "no:$x"
          fi
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return 3
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer a b
