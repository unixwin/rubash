printf 'q7\n' > >(read tag; case $tag in q?) echo queue ;; *) echo other ;; esac)
