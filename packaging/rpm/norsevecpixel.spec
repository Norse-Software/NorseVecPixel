# RPM spec that packages an already built release binary (rpmbuild -bb --define "_sourcedir <repository root>").
# Prepared, untested (rpmbuild was not available).
Name:           norsevecpixel
Version:        26.12.4
Release:        0.1.alpha%{?dist}
Summary:        Modular graphics editor (vector, pixel, layout)
License:        MIT
URL:            https://github.com/Norse-Software/NorseVecPixel
Requires:       vulkan-loader
Requires:       fontconfig
Recommends:     xdg-desktop-portal
Recommends:     mesa-vulkan-drivers

%description
GPU-accelerated graphics editor with Vector, Pixel and Layout personas.

%install
install -Dm755 %{_sourcedir}/target/release/norsevecpixel %{buildroot}%{_bindir}/norsevecpixel
install -Dm644 %{_sourcedir}/assets/no.norsesoftware.norsevecpixel.desktop %{buildroot}%{_datadir}/applications/no.norsesoftware.norsevecpixel.desktop
install -Dm644 %{_sourcedir}/assets/no.norsesoftware.norsevecpixel.metainfo.xml %{buildroot}%{_datadir}/metainfo/no.norsesoftware.norsevecpixel.metainfo.xml
install -Dm644 %{_sourcedir}/assets/no.norsesoftware.norsevecpixel.mime.xml %{buildroot}%{_datadir}/mime/packages/no.norsesoftware.norsevecpixel.xml
install -Dm644 %{_sourcedir}/assets/icon/norsevecpixel.png %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/no.norsesoftware.norsevecpixel.png
install -Dm644 %{_sourcedir}/assets/icons/own/app.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/no.norsesoftware.norsevecpixel.svg
install -Dm644 %{_sourcedir}/packaging/man/norsevecpixel.1 %{buildroot}%{_mandir}/man1/norsevecpixel.1
install -Dm644 %{_sourcedir}/LICENSE %{buildroot}%{_datadir}/licenses/norsevecpixel/LICENSE
install -Dm644 %{_sourcedir}/assets/THIRD_PARTY_NOTICES.txt %{buildroot}%{_datadir}/doc/norsevecpixel/THIRD_PARTY_NOTICES.txt

%files
%{_bindir}/norsevecpixel
%{_datadir}/applications/no.norsesoftware.norsevecpixel.desktop
%{_datadir}/metainfo/no.norsesoftware.norsevecpixel.metainfo.xml
%{_datadir}/mime/packages/no.norsesoftware.norsevecpixel.xml
%{_datadir}/icons/hicolor/256x256/apps/no.norsesoftware.norsevecpixel.png
%{_datadir}/icons/hicolor/scalable/apps/no.norsesoftware.norsevecpixel.svg
%{_mandir}/man1/norsevecpixel.1*
%{_datadir}/licenses/norsevecpixel/LICENSE
%{_datadir}/doc/norsevecpixel/THIRD_PARTY_NOTICES.txt
