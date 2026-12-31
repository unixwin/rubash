shopt -u extglob
pat='@(north|south)'
case north in $pat) printf arm ;; *) printf other ;; esac
